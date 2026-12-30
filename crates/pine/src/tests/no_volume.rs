//! Markets that report no volume (forex, metals, CFDs, bonds: their bars carry `NaN`) follow their
//! feed as every other market does: a price is a tick, not another history to replay.

use std::collections::HashMap;

use crate::compiler::NoLibraries;
use crate::compiler::program::VisualOutput;
use crate::fixtures::{limits, symbol};
use crate::runtime::execution::{ExecutionController, ExecutionUpdate};
use crate::runtime::support::{ChartSpan, SecurityDataProvider, SecurityKey};
use local_charts_market_core::market::bucket::bucket_start_ms;
use local_charts_market_core::{Kline, Timeframe};

const MINUTE: i64 = 60_000;
const DAY: i64 = 1_440 * MINUTE;
/// 2026-12-16 00:00 UTC.
const MIDNIGHT: i64 = 20_803 * DAY;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, count: usize) -> usize {
        (self.next() * count as f64) as usize
    }
}

fn candle(open_time: i64, length: i64, volume: f64) -> Kline {
    let at = |ms: i64| 100.0 + 9.0 * (ms as f64 / 7.1e6).sin() + (ms as f64 / 1.3e5).cos();
    let (open, close) = (at(open_time), at(open_time + length));
    Kline {
        open_time,
        close_time: open_time + length - 1,
        open,
        high: open.max(close) + 0.1,
        low: open.min(close) - 0.1,
        close,
        volume,
    }
}

/// Days, weeks and months for the studies that request them.
struct Higher;

impl SecurityDataProvider for Higher {
    fn candles(&self, _: &SecurityKey) -> Option<Vec<Kline>> {
        None
    }

    fn candles_over(&self, key: &SecurityKey, chart: ChartSpan) -> Option<Vec<Kline>> {
        let (timeframe, days) = match key.interval {
            interval if interval < 100_000.0 => (Timeframe::DAY_1, 1),
            interval if interval < 700_000.0 => (Timeframe::WEEK_1, 7),
            _ => (Timeframe::MONTH_1, 31),
        };
        let mut at = chart.start_ms - 210 * days * DAY;
        let mut candles: Vec<Kline> = Vec::new();
        while at < chart.end_ms {
            let open = bucket_start_ms(timeframe, at);
            if candles.last().is_none_or(|last| last.open_time < open) {
                candles.push(candle(open, days * DAY, f64::NAN));
            }
            at += DAY;
        }
        Some(candles)
    }
}

fn controller(source: &str) -> ExecutionController {
    ExecutionController::new(
        source,
        HashMap::new(),
        symbol(),
        None,
        limits(),
        &NoLibraries,
        Some(Box::new(Higher)),
        None,
    )
    .expect("a valid script")
    .with_timeframe(Timeframe::MINUTE_1)
}

/// The desk's studies on an intraday chart.
fn studies() -> Vec<(&'static str, String)> {
    let averages = include_str!("../../../../src/model/chart/ib_desk/averages.pine");
    let local = [
        (
            "ema",
            include_str!("../../../../src/model/chart/ib_desk/ema.pine"),
        ),
        (
            "vwap",
            include_str!("../../../../src/model/chart/ib_desk/vwap.pine"),
        ),
        (
            "volume",
            include_str!("../../../../src/model/chart/ib_desk/volume.pine"),
        ),
        (
            "adr",
            include_str!("../../../../src/model/chart/ib_desk/adr.pine"),
        ),
    ];
    local
        .into_iter()
        .map(|(name, source)| (name, source.to_owned()))
        .chain(
            [("sma D", "D"), ("sma W", "W"), ("sma M", "M")]
                .map(|(name, period)| (name, averages.replace("PERIOD", period))),
        )
        .collect()
}

/// Scripts that read the volume, and one that trades on it.
const READS_VOLUME: [(&str, &str); 3] = [
    (
        "built-ins",
        "//@version=6\nindicator(\"V\")\nplot(ta.obv)\nplot(ta.mfi(hlc3, 5))\nplot(ta.vwma(close, 5))\n\
         plot(ta.pvt)\nplot(ta.accdist)\nplot(ta.sma(volume, 3))\nplot(ta.highest(volume, 4))",
    ),
    (
        "state",
        "//@version=6\nindicator(\"V\")\nvar total = 0.0\nvar unknown = 0\ntotal += nz(volume)\n\
         if na(volume)\n    unknown += 1\nplot(total)\nplot(unknown)\nplot(volume[2])\n\
         plotshape(na(volume) != na(volume[1]))",
    ),
    (
        "strategy",
        "//@version=6\nstrategy(\"V\")\nif na(volume) ? close > open : volume > volume[1]\n    \
         strategy.entry(\"L\", strategy.long)\nelse\n    strategy.close(\"L\")\nplot(strategy.netprofit)",
    ),
];

/// All of an output to the bit (but for which `NaN` it is), as `==` finds a `NaN` unequal to itself.
fn drawn(output: &VisualOutput) -> String {
    format!("{output:?}")
}

/// A live feed that does what feeds do, one thing at a time.
struct Feed {
    bars: Vec<Kline>,
    now: i64,
    /// What it says of a new bar's volume.
    volume: f64,
}

impl Feed {
    fn new(bars: usize, volume: f64) -> Self {
        // The newest bar is forming a little after midnight, so a day opens within the history.
        let newest = MIDNIGHT + 10 * MINUTE;
        Self {
            bars: (0..bars as i64)
                .rev()
                .map(|back| candle(newest - back * MINUTE, MINUTE, volume))
                .collect(),
            now: newest + 5_000,
            volume,
        }
    }

    fn price(&mut self, price: f64) {
        self.now += 250;
        let last = self.bars.last_mut().expect("bars");
        last.close = price;
        last.high = last.high.max(price);
        last.low = last.low.min(price);
    }

    /// One random thing; says which.
    fn step(&mut self, rng: &mut Rng) -> &'static str {
        let count = self.bars.len();
        match rng.below(20) {
            0..8 => {
                self.price(95.0 + rng.next() * 10.0);
                "tick"
            }
            8 | 9 => {
                self.now += 1_000;
                "nothing new"
            }
            10 | 11 => {
                self.now = self.bars[count - 1].close_time + 1;
                "the clock passes the close"
            }
            12..15 => {
                let open = self.bars[count - 1].open_time + MINUTE;
                self.now = self.now.max(open + 1);
                self.bars.push(candle(open, MINUTE, self.volume));
                "a new bar"
            }
            15 => {
                self.bars[count - 2].close += 0.25;
                self.bars[count - 2].high += 0.25;
                "a correction of the closed bar"
            }
            16 => {
                let at = rng.below(count);
                self.bars[at].low -= 0.25;
                "a correction in the history"
            }
            17 => {
                let last = self.bars.last_mut().expect("bars");
                last.volume = if last.volume.is_nan() { 40.0 } else { f64::NAN };
                self.volume = last.volume;
                "the newest bar's volume comes or goes"
            }
            18 => {
                self.volume = if self.volume.is_nan() { 70.0 } else { f64::NAN };
                self.bars
                    .iter_mut()
                    .for_each(|bar| bar.volume = self.volume);
                "all volume comes or goes"
            }
            _ if rng.next() < 0.5 => {
                self.bars.remove(0);
                "the window moves on"
            }
            _ => {
                let open = self.bars[0].open_time - MINUTE;
                self.bars.insert(0, candle(open, MINUTE, self.volume));
                "an older bar"
            }
        }
    }

    /// The same feed of a market that does report volume, one for every unknown.
    fn with_volume(&self) -> Vec<Kline> {
        let known = |bar: &Kline| Kline {
            volume: if bar.volume.is_nan() { 1.0 } else { bar.volume },
            ..bar.clone()
        };
        self.bars.iter().map(known).collect()
    }
}

#[test]
fn a_price_without_volume_is_a_tick_and_nothing_new_is_nothing() {
    let mut feed = Feed::new(40, f64::NAN);
    let mut run =
        controller("//@version=6\nindicator(\"T\")\nvarip runs = 0\nruns += 1\nplot(runs)");
    let runs =
        |update: &ExecutionUpdate| update.output.plots[0].values.iter().next_back().flatten();
    assert!(run.update(&feed.bars, None, feed.now).rebuilt);
    let loaded = runs(&run.update(&feed.bars, None, feed.now)).expect("a count");
    for tick in 1..=5 {
        feed.price(100.0 + f64::from(tick));
        let update = run.update(&feed.bars, None, feed.now);
        assert!(!update.rebuilt);
        assert_eq!(runs(&update), Some(loaded + f64::from(tick)));
        let again = run.update(&feed.bars, None, feed.now);
        assert!(!again.rebuilt);
        assert_eq!(
            runs(&again),
            Some(loaded + f64::from(tick)),
            "not run again"
        );
    }
}

/// An alert's run says nothing of a replay, so one that replayed on every price never spoke.
#[test]
fn an_alert_hears_each_price_and_close_without_volume() {
    let mut feed = Feed::new(40, f64::NAN);
    let mut run = controller(
        "//@version=6\nindicator(\"A\")\nalert(\"tick\", alert.freq_all)\n\
         alert(\"close\", alert.freq_once_per_bar_close)",
    );
    let mut heard = |feed: &Feed| run.update_alerts(&feed.bars, feed.now, None, false).len();
    assert_eq!(heard(&feed), 0, "the warm-up");
    feed.price(101.0);
    assert_eq!(heard(&feed), 1);
    assert_eq!(heard(&feed), 0, "nothing new");
    feed.now = feed.bars[39].close_time;
    assert_eq!(heard(&feed), 2, "the last run of the bar, and its close");
}

/// A script that stopped is not started again by what a live feed does.
#[test]
fn a_stopped_script_stays_stopped_without_volume() {
    let mut feed = Feed::new(40, f64::NAN);
    let mut run =
        controller("//@version=6\nindicator(\"T\")\nplot(close)\nruntime.error(\"stop\")");
    assert!(run.update(&feed.bars, None, feed.now).error.is_some());
    feed.price(101.0);
    let update = run.update(&feed.bars, None, feed.now);
    assert!(!update.rebuilt && update.error.is_some());
}

/// Whatever the feed does, a run that followed it draws what one started on its bars draws.
#[test]
fn a_followed_feed_draws_what_a_fresh_replay_draws() {
    // The averages of higher timeframes are left out: a bar run live keeps the day's value as it
    // was then, with volume or without (see the next test).
    let scripts = studies()
        .into_iter()
        .filter(|(name, _)| !name.starts_with("sma") && *name != "adr")
        .chain(READS_VOLUME.map(|(name, source)| (name, source.to_owned())));
    for (name, source) in scripts {
        let mut replays = 0;
        for seed in 0..12 {
            let mut rng = Rng(seed * 77 + 5);
            let mut feed = Feed::new(
                30 + rng.below(30),
                if seed % 3 == 2 { 9.0 } else { f64::NAN },
            );
            let mut run = controller(&source);
            run.update(&feed.bars, None, feed.now);
            for step in 0..60 {
                let forming = feed.bars.last().expect("bars").close_time > feed.now;
                let what = feed.step(&mut rng);
                let followed = run.update(&feed.bars, None, feed.now);
                let fresh = controller(&source).update(&feed.bars, None, feed.now);
                assert!(followed.error.is_none(), "{name}: {:?}", followed.error);
                if name == "strategy" && !followed.rebuilt {
                    // It skips ticks, so its forming bar draws nothing until something is replayed.
                    let trades = |update: &ExecutionUpdate| {
                        let report = update.output.strategy.as_ref().expect("a strategy");
                        format!("{:?}", report.trades)
                    };
                    assert_eq!(
                        trades(&followed),
                        trades(&fresh),
                        "{name} {seed}.{step}: {what}"
                    );
                } else {
                    assert_eq!(
                        drawn(&followed.output),
                        drawn(&fresh.output),
                        "{name} {seed}.{step}: {what}"
                    );
                }
                // Prices, new bars and time are followed; only another history is replayed.
                if forming && matches!(what, "tick" | "nothing new" | "a new bar") {
                    assert!(!followed.rebuilt, "{name} {seed}.{step}: {what}");
                }
                replays += usize::from(followed.rebuilt);
            }
        }
        assert!(replays > 0, "{name}: corrections are replayed");
    }
}

/// A script that reads no volume does the same on a feed without it as on the same feed with it: it
/// replays on the same updates and draws the same, to the bit.
#[test]
fn a_feed_without_volume_is_followed_as_the_same_feed_with_it() {
    let studies = studies()
        .into_iter()
        .filter(|(name, _)| !matches!(*name, "vwap" | "volume"));
    for (name, source) in studies {
        for seed in 0..12 {
            let mut rng = Rng(seed * 131 + 3);
            let mut feed = Feed::new(30, f64::NAN);
            let (mut without, mut with) = (controller(&source), controller(&source));
            without.update(&feed.bars, None, feed.now);
            with.update(&feed.with_volume(), None, feed.now);
            for step in 0..60 {
                let what = feed.step(&mut rng);
                let without = without.update(&feed.bars, None, feed.now);
                let with = with.update(&feed.with_volume(), None, feed.now);
                assert_eq!(
                    without.rebuilt, with.rebuilt,
                    "{name} {seed}.{step}: {what}"
                );
                assert_eq!(
                    drawn(&without.output),
                    drawn(&with.output),
                    "{name} {seed}.{step}: {what}"
                );
            }
        }
    }
}

/// Cycles this thread has run, where the system counts them.
#[cfg(windows)]
fn cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn QueryThreadCycleTime(thread: isize, cycles: *mut u64) -> i32;
    }
    let mut cycles = 0;
    // SAFETY: the pseudo-handle of this thread is always valid, and `cycles` outlives the call.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

#[cfg(not(windows))]
fn cycles() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);
    start.elapsed().as_nanos() as u64
}

/// Cycles in a microsecond: the best of a few spins, as a preempted one reads low.
fn cycles_per_us() -> f64 {
    let spin = |_| {
        let (from, started) = (cycles(), std::time::Instant::now());
        while started.elapsed().as_micros() < 5_000 {}
        (cycles() - from) as f64 / (started.elapsed().as_nanos() as f64 / 1_000.0)
    };
    (0..20).map(spin).fold(0.0, f64::max)
}

/// What one price costs the desk's studies, without volume and with it. One line a case; `us` is
/// this thread's processor time for one chart's update. `NO_VOLUME_BARS` and `NO_VOLUME_CHARTS`
/// are lists of sizes. Two builds that print another checksum did not compute the same.
///
/// `cargo test --release -p local-charts-pine --lib --features alloc-count a_price_on_the_desk -- --ignored --nocapture`
#[test]
#[ignore = "benchmark"]
fn a_price_on_the_desk() {
    use crate::alloc_count::snapshot;
    use crate::tests::bench::checksum;
    let list = |name: &str, default: &str| -> Vec<usize> {
        let text = std::env::var(name).unwrap_or_else(|_| default.to_owned());
        text.split(',')
            .map(|n| n.parse().expect("a number"))
            .collect()
    };
    let rate = cycles_per_us();
    let studies: Vec<_> = studies()
        .into_iter()
        .filter(|(name, _)| *name != "adr")
        .collect();
    for charts in list("NO_VOLUME_CHARTS", "1,10") {
        for bars in list("NO_VOLUME_BARS", "500,5000,20000") {
            if charts * bars > 50_000 {
                continue;
            }
            for (volume, known) in [("none", f64::NAN), ("real", 500.0)] {
                let mut feeds: Vec<_> = (0..charts)
                    .map(|_| {
                        let feed = Feed::new(bars, known);
                        let runs: Vec<_> = studies
                            .iter()
                            .map(|(_, source)| {
                                let mut run = controller(source);
                                run.update(&feed.bars, None, feed.now);
                                run
                            })
                            .collect();
                        (feed, runs)
                    })
                    .collect();
                let rounds = if charts == 1 { 5 } else { 2 };
                let mut sum = 0u64;
                // A new price, then the same bars again.
                for (what, moves) in [("price", true), ("unchanged", false)] {
                    let (mut spent, mut least, mut replays) = (0, u64::MAX, 0);
                    let (mut allocations, mut bytes) = (0, 0);
                    for round in 0..rounds {
                        for (feed, runs) in &mut feeds {
                            if moves {
                                feed.price(100.0 + round as f64 * 0.37);
                            }
                            let (from, before) = (cycles(), snapshot());
                            let updates: Vec<_> = runs
                                .iter_mut()
                                .map(|run| run.update(&feed.bars, None, feed.now))
                                .collect();
                            let took = cycles() - from;
                            let after = snapshot();
                            spent += took;
                            least = least.min(took);
                            allocations += after.allocations - before.allocations;
                            bytes += after.bytes - before.bytes;
                            for update in &updates {
                                replays += usize::from(update.rebuilt);
                                sum = sum.rotate_left(1) ^ checksum(&update.output);
                            }
                        }
                    }
                    let updates = (rounds * charts) as u64;
                    println!(
                        "PRICE charts={charts} bars={bars} volume={volume} {what} us={:.1} least={:.1} \
                         replays={replays}/{} allocs={} KB={} checksum={sum:016x}",
                        spent as f64 / updates as f64 / rate,
                        least as f64 / rate,
                        updates * studies.len() as u64,
                        allocations / updates,
                        bytes / updates / 1024,
                    );
                }
            }
        }
    }
}
