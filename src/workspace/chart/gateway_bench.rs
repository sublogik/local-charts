//! What it takes to open a desk of 24-hour charts with their studies: the app's own fetch path,
//! workers and gateway against the fake Trader Workstation on this computer. It prints waits,
//! request counts and peak rates, and fails on none of them.
//!
//! `LC_CHARTS` (10), `LC_LATENCY` and `LC_NIGHT` (ms a reply takes, 350), `LC_PHASES` (`open`),
//! `LC_LIMIT` (seconds a phase may take, 100), `LC_SILENT` (how many symbols never answer for the
//! years before they were listed, `LC_AGE` days ago (300); `LC_SILENT_MS` makes them slow instead),
//! `LC_DIGEST` (Unix ms: prints a digest of every candle and study value before it, and from
//! `LC_DIGEST_FROM` on) and `LC_VERBOSE` change a run. Each run needs a process of its own.
//!
//! `LC_SET=averages` opens intraday charts with nothing but the daily, weekly and monthly SMAs and
//! the three EMAs, and tells when each has its longest average on the newest bar.
//! `LC_SET=stress` opens ten charts of one symbol with five scripts each that read the same
//! `request.security` series, whose answers arrive together. `LC_SESSION` (`extended`) replaces the
//! desk's 24 hours. `LC_TOGETHER=1` holds the answers back so that all charts' candles arrive in one
//! moment and what their studies asked for in another. On Windows each phase also tells how busy the
//! process and its script workers were, and how late a thread that wakes every 16 ms got its turn.
//! That is no frame time: nothing is drawn here. `LC_WATCH` (seconds) goes on watching a phase that is
//! complete, for what is asked again later.
use super::Chart;
use crate::host::pine::chart::{ChartFrame, ChartRuns, Series};
use crate::model::chart::ib_desk::{self, HistoryStudy};
use crate::service::fake_tws::{FakeTws, Request};
use crate::service::ibkr::Connection;
use crate::workspace::ChartWorkspace;
use crate::workspace::test_support::empty_workspace;
use eframe::egui;
use local_charts_market_core::market::history::SCRIPT_DEPTH;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Timeframe};
use local_charts_pine::compiler::program::SymbolInfo;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

const NAMES: [&str; 16] = [
    "QAAA", "QAAB", "QAAC", "QAAD", "QAAE", "QAAF", "QAAG", "QAAH", "QAAI", "QAAJ", "QAAK", "QAAL",
    "QAAM", "QAAN", "QAAO", "QAAP",
];

/// The desk: the first chart of a small run is the busiest kind.
const DESK: [Timeframe; 10] = [
    Timeframe::MINUTE_1,
    Timeframe::DAY_1,
    Timeframe::MINUTE_5,
    Timeframe::WEEK_1,
    Timeframe::MINUTE_1,
    Timeframe::MINUTE_5,
    Timeframe::MINUTE_15,
    Timeframe::MINUTE_30,
    Timeframe::HOUR_1,
    Timeframe::DAY_1,
];

/// The charts of `LC_SET=averages`.
const INTRADAY: [Timeframe; 10] = [
    Timeframe::MINUTE_1,
    Timeframe::MINUTE_5,
    Timeframe::MINUTE_15,
    Timeframe::MINUTE_30,
    Timeframe::HOUR_1,
    Timeframe::MINUTE_1,
    Timeframe::MINUTE_5,
    Timeframe::MINUTE_15,
    Timeframe::MINUTE_30,
    Timeframe::HOUR_1,
];

/// What `LC_SET=averages` times, in the order of [`average`].
const AVERAGES: [&str; 4] = ["SMA-D", "SMA-W", "SMA-M", "EMA"];

/// Which of [`AVERAGES`] a script is.
fn average(source: &str) -> Option<usize> {
    match ib_desk::history_study(source) {
        Some(HistoryStudy::Daily) => Some(0),
        Some(HistoryStudy::Weekly) => Some(1),
        Some(HistoryStudy::Monthly) => Some(2),
        Some(HistoryStudy::Adr) => None,
        None => source.contains("EMA 8 12 21").then_some(3),
    }
}

fn is_set(name: &str, value: &str) -> bool {
    std::env::var(name).is_ok_and(|set| set == value)
}

fn timeframes() -> &'static [Timeframe; 10] {
    if is_set("LC_SET", "averages") || is_set("LC_SET", "stress") {
        &INTRADAY
    } else {
        &DESK
    }
}

fn knob(name: &str, or: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(or)
}

/// When a chart first had each thing, in seconds.
#[derive(Default, Clone)]
struct Seen {
    first: Option<f64>,
    whole: Option<f64>,
    studies: Option<f64>,
    deep: Option<f64>,
    averages: [Option<f64>; AVERAGES.len()],
    /// It had candles or a preview and then showed none.
    blanked: bool,
}

struct Desk {
    fake: FakeTws,
    workspace: ChartWorkspace,
    runs: Vec<ChartRuns>,
    ctx: egui::Context,
}

impl Desk {
    fn open(charts: usize) -> Self {
        let fake = FakeTws::start("127.0.0.1:0").unwrap();
        Self::describe(&fake);
        crate::service::ibkr::apply(Connection {
            host: "127.0.0.1".into(),
            port: Some(fake.port()),
            reserved_lines: 0,
        });
        let mut workspace = empty_workspace(1);
        for (index, timeframe) in timeframes().iter().take(charts).enumerate() {
            let stress = is_set("LC_SET", "stress");
            let name = NAMES[if stress { 0 } else { index }];
            let mut saved = ib_desk::chart(index as u64 + 1, name.into(), *timeframe, 200);
            if stress {
                saved.pine_instances.truncate(5);
                assert_eq!(saved.pine_instances.len(), 5);
                for (script, study) in saved.pine_instances.iter_mut().enumerate() {
                    study.script_id = None;
                    study.inputs.clear();
                    study.style_overrides.clear();
                    study.visible = true;
                    study.source = format!(
                        "//@version=6\nindicator(\"Same series {script}\", overlay = true)\nplot(request.security(syminfo.tickerid, \"30\", ta.sma(close, {})))\n",
                        5 + script
                    )
                    .into();
                }
            }
            if is_set("LC_SET", "averages") {
                saved
                    .pine_instances
                    .retain(|study| average(&study.source).is_some());
                assert_eq!(saved.pine_instances.len(), AVERAGES.len());
            }
            if is_set("LC_SESSION", "extended") {
                saved.session = SessionMode::Extended;
            }
            workspace
                .charts
                .push(Chart::from_session(saved, *timeframe));
        }
        Self {
            fake,
            runs: (0..charts).map(|_| ChartRuns::default()).collect(),
            workspace,
            ctx: egui::Context::default(),
        }
    }

    fn describe(fake: &FakeTws) {
        let mut options = fake.options();
        let latency = knob("LC_LATENCY", 350);
        options.around_the_clock = true;
        options.history_latency = Duration::from_millis(latency);
        options.night_latency = Some(Duration::from_millis(knob("LC_NIGHT", latency)));
        options.update_every = Duration::from_secs(1);
        let late = Some(knob("LC_SILENT_MS", 0))
            .filter(|ms| *ms > 0)
            .map(Duration::from_millis);
        for name in NAMES.iter().take(knob("LC_SILENT", 0) as usize) {
            options
                .listed
                .insert(name, (knob("LC_AGE", 300) as i64, late));
        }
    }

    /// One frame. Whether every study of each chart has drawn is the answer.
    fn frame(&mut self) -> Vec<bool> {
        self.workspace.update_market_data(&self.ctx);
        let shared = self.workspace.shared_timeframe;
        self.workspace
            .charts
            .iter()
            .zip(&mut self.runs)
            .map(|(chart, runs)| {
                if chart.candles.is_empty() {
                    return false;
                }
                let studies = chart.chart.pine_instances().to_vec();
                let frame = ChartFrame {
                    series: Series {
                        adjusted_history: None,
                        symbol: SymbolInfo::of_market(
                            DataSource::Ibkr,
                            &chart.symbol,
                            chart.venue_symbol().session(),
                        ),
                        timeframe: Some(chart.timeframe_in(shared)),
                        construction: None,
                        bar_seconds: None,
                    },
                    bars: &chart.candles,
                    theme: Default::default(),
                    visible_range: None,
                    replayed: false,
                };
                runs.update(&self.ctx, &frame, &studies);
                studies
                    .iter()
                    .filter(|study| study.visible)
                    .all(|study| runs.error(study.id).is_none() && runs.output(study.id).is_some())
            })
            .collect()
    }

    /// Which of [`AVERAGES`] the chart at `index` shows whole: every line has its newest value.
    fn averages(&self, index: usize) -> [bool; AVERAGES.len()] {
        let mut whole = [false; AVERAGES.len()];
        for study in self.workspace.charts[index].chart.pine_instances() {
            if let Some(which) = average(&study.source)
                && let Some(output) = self.runs[index].output(study.id)
            {
                whole[which] = !output.plots.is_empty()
                    && output.plots.iter().all(|plot| {
                        let newest = plot.values.iter().next_back();
                        newest.is_some_and(|value| value.is_some_and(f64::is_finite))
                    });
            }
        }
        whole
    }

    /// Runs frames until the charts of `which` have everything, or the time is up. `cleared` says
    /// their candles were dropped just before.
    fn settle(&mut self, phase: &str, which: &[usize]) {
        let limit = Duration::from_secs(knob("LC_LIMIT", 100));
        let mark = self.fake.requests().len();
        let start = Instant::now();
        let load = load::Watch::start();
        let mut longest_pass = Duration::ZERO;
        let mut seen = vec![Seen::default(); self.workspace.charts.len()];
        for &index in which {
            self.runs[index] = ChartRuns::default();
        }
        loop {
            if is_set("LC_TOGETHER", "1") {
                // Everything asked for before each of these moments is answered in it.
                let now = start.elapsed();
                let moment = [1_500, 4_000].map(Duration::from_millis);
                let latency = moment
                    .iter()
                    .find(|moment| **moment > now)
                    .map_or(Duration::from_millis(knob("LC_LATENCY", 350)), |moment| {
                        *moment - now
                    });
                let mut options = self.fake.options();
                options.history_latency = latency;
                options.night_latency = Some(latency);
            }
            let pass = Instant::now();
            let drawn = self.frame();
            longest_pass = longest_pass.max(pass.elapsed());
            let at = start.elapsed().as_secs_f64();
            for &index in which {
                let (chart, seen) = (&self.workspace.charts[index], &mut seen[index]);
                if chart.candles.is_empty() {
                    seen.blanked |= seen.first.is_some();
                    continue;
                }
                seen.first.get_or_insert(at);
                if chart.partial.is_none() && chart.error.is_none() && !chart.loading {
                    seen.whole.get_or_insert(at);
                }
                if chart.candles.len() >= SCRIPT_DEPTH || chart.older.is_exhausted() {
                    seen.deep.get_or_insert(at);
                }
                if drawn[index] {
                    seen.studies.get_or_insert(at);
                }
            }
            for &index in which.iter().filter(|_| is_set("LC_SET", "averages")) {
                for (which, whole) in self.averages(index).into_iter().enumerate() {
                    if whole {
                        seen[index].averages[which].get_or_insert(at);
                    }
                }
            }
            let done = which.iter().all(|&index| {
                let seen = &seen[index];
                seen.whole.is_some()
                    && seen.studies.is_some()
                    && seen.deep.is_some()
                    && (!is_set("LC_SET", "averages") || seen.averages.iter().all(Option::is_some))
            });
            let watched = start.elapsed() >= Duration::from_secs(knob("LC_WATCH", 0));
            if (done && watched) || start.elapsed() > limit {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        load.report(phase, longest_pass);
        let column = |pick: &dyn Fn(&Seen) -> Option<f64>| {
            let mut times: Vec<f64> = which.iter().filter_map(|&i| pick(&seen[i])).collect();
            times.sort_by(f64::total_cmp);
            match times.last() {
                None => "none".to_owned(),
                Some(last) => {
                    let median = times[(times.len() - 1) / 2];
                    format!("{median:.2}/{last:.2} ({}/{})", times.len(), which.len())
                }
            }
        };
        eprintln!(
            "[{phase}] median/last s: first={} whole={} studies={} older={} blanked={}",
            column(&|s| s.first),
            column(&|s| s.whole),
            column(&|s| s.studies),
            column(&|s| s.deep),
            seen.iter().filter(|s| s.blanked).count()
        );
        if is_set("LC_SET", "averages") {
            let each: Vec<String> = AVERAGES
                .iter()
                .enumerate()
                .map(|(which, name)| format!("{name}={}", column(&|s| s.averages[which])))
                .collect();
            eprintln!("[{phase}] {}", each.join(" "));
        }
        self.report(phase, mark, start);
    }

    fn idle(&mut self, phase: &str, time: Duration) {
        let mark = self.fake.requests().len();
        let start = Instant::now();
        while start.elapsed() < time {
            self.frame();
            std::thread::sleep(Duration::from_millis(50));
        }
        let charts = &self.workspace.charts;
        eprintln!(
            "[{phase}] charts with candles={} with a gap or error={}",
            charts.iter().filter(|c| !c.candles.is_empty()).count(),
            charts
                .iter()
                .filter(|c| c.series_gap_since_ms.is_some() || c.error.is_some())
                .count()
        );
        self.report(phase, mark, start);
    }

    fn report(&self, phase: &str, mark: usize, start: Instant) {
        let log = self.fake.requests();
        let log = &log[mark.min(log.len())..];
        let (mut open, mut most_open) = (0_i64, 0_i64);
        for request in log {
            match request.kind {
                "historical" => open += 1,
                "replied" | "refused" => open -= 1,
                _ => {}
            }
            most_open = most_open.max(open);
        }
        let sent: Vec<&Request> = log
            .iter()
            .filter(|r| !matches!(r.kind, "sent-bars" | "replied" | "refused" | "unanswered"))
            .collect();
        let history: Vec<&Request> = sent
            .iter()
            .copied()
            .filter(|r| r.kind == "historical")
            .collect();
        let peak = |items: &[&Request], window: Duration| {
            (0..items.len())
                .map(|first| {
                    items[first..]
                        .iter()
                        .take_while(|r| r.at.duration_since(items[first].at) < window)
                        .count()
                })
                .max()
                .unwrap_or(0)
        };
        let mut same: HashMap<&str, Vec<&Request>> = HashMap::new();
        for request in &history {
            same.entry(&request.detail).or_default().push(request);
        }
        let repeated: usize = same
            .values()
            .flat_map(|asked| asked.windows(2))
            .filter(|pair| pair[1].at.duration_since(pair[0].at) < Duration::from_secs(15))
            .count();
        let bars: usize = log
            .iter()
            .filter(|r| r.kind == "sent-bars")
            .filter_map(|r| r.detail.parse::<usize>().ok())
            .sum();
        let second = Duration::from_secs(1);
        eprintln!(
            "[{phase}] history={} kept={} bars={bars} peak/s={} most_open={most_open} repeated_15s={repeated} messages={} messages_peak/s={} refused={} unanswered={} took={:.1}s",
            history.len(),
            history
                .iter()
                .filter(|r| r.detail.contains("keep=true"))
                .count(),
            peak(&history, second),
            sent.len(),
            peak(&sent, second),
            log.iter().filter(|r| r.kind == "refused").count(),
            log.iter().filter(|r| r.kind == "unanswered").count(),
            start.elapsed().as_secs_f64()
        );
        // The rules people quote, over sliding windows, whether or not they bind bars this long.
        let secs = |r: &Request| r.at.duration_since(start).as_secs_f64();
        let source = |r: &Request| {
            let part = |key: &str| {
                let found = r.detail.split(' ').find(|word| word.starts_with(key));
                found.unwrap_or_default().to_owned()
            };
            let name = r.detail.split(' ').next().unwrap_or_default().to_owned();
            (name, part("via="), part("what="))
        };
        // The same question but for the second it ends at, as one that ends now always differs.
        let question = |r: &Request| {
            let mut parts = r.detail.split('"');
            let (before, _, after) = (parts.next(), parts.next(), parts.next());
            format!("{before:?}{after:?}")
        };
        let end = |r: &Request| {
            let text = r.detail.split('"').nth(1).unwrap_or_default();
            text.rsplit_once(':').map(|(minutes, _)| minutes.to_owned())
        };
        let earlier = |at: usize, within: Duration| {
            let now = history[at].at;
            history[..at]
                .iter()
                .rev()
                .take_while(move |r| now.duration_since(r.at) < within)
        };
        let (two, fifteen) = (Duration::from_secs(2), Duration::from_secs(15));
        let sources: Vec<_> = history.iter().map(|r| source(r)).collect();
        let of_contract: Vec<usize> = (0..history.len())
            .map(|at| {
                1 + earlier(at, two)
                    .filter(|r| source(r) == sources[at])
                    .count()
            })
            .collect();
        let alike = (0..history.len())
            .filter(|&at| {
                let this = history[at];
                earlier(at, fifteen).any(|r| question(r) == question(this) && end(r) == end(this))
            })
            .count();
        let quiet = history
            .windows(2)
            .position(|pair| pair[1].at.duration_since(pair[0].at) >= Duration::from_secs(10))
            .map_or(history.len(), |last| last + 1);
        let watched = start.elapsed().as_secs_f64();
        let between = |from: f64, to: f64| {
            let inside = history.iter().filter(|r| (from..to).contains(&secs(r)));
            inside.count()
        };
        let last_minute = between((watched - 60.0).max(0.0), watched);
        eprintln!(
            "[{phase}] windows: peak_1s={} peak_2s={} peak_10s={} in_60s={} until_quiet={quiet} quiet_at={:.1}s after_30s={} contract_2s_most={} contract_2s_sixth_or_more={} alike_15s={alike} last_minute={last_minute} ten_minutes={:.0}",
            peak(&history, second),
            peak(&history, two),
            peak(&history, Duration::from_secs(10)),
            between(0.0, 60.0),
            quiet.checked_sub(1).map_or(0.0, |last| secs(history[last])),
            between(30.0, f64::MAX),
            of_contract.iter().max().unwrap_or(&0),
            of_contract.iter().filter(|count| **count >= 6).count(),
            history.len() as f64 + (600.0 - watched).max(0.0) / 60.0 * last_minute as f64,
        );
        // The desk's one weekly chart, whose oldest page the release repeats for ever.
        let weekly = format!("{} ", NAMES[3]);
        let others: Vec<&Request> = history
            .iter()
            .copied()
            .filter(|r| !r.detail.starts_with(&weekly))
            .collect();
        let others_between = |from: f64, to: f64| {
            let inside = others.iter().filter(|r| (from..to).contains(&secs(r)));
            inside.count()
        };
        eprintln!(
            "[{phase}] others: all_but_weekly={} all_but_weekly_60s={} all_but_weekly_ten_minutes={:.0}",
            others.len(),
            others_between(0.0, 60.0),
            others.len() as f64
                + (600.0 - watched).max(0.0) / 60.0
                    * others_between((watched - 60.0).max(0.0), watched) as f64,
        );
        eprintln!(
            "[{phase}] messages: peak_1s={} peak_2s={} peak_10s={} steps_after_a_long_page={}",
            peak(&sent, second),
            peak(&sent, two),
            peak(&sent, Duration::from_secs(10)),
            steps_after_a_long_page(&history)
        );
        if knob("LC_VERBOSE", 0) > 0 {
            for request in &sent {
                let at = request.at.duration_since(start).as_secs_f64();
                eprintln!("  {at:7.2} {} {}", request.kind, request.detail);
            }
        }
    }

    /// What every chart and study holds of the time before `until`, so that two builds started in
    /// the same minute can be compared.
    fn digest(&mut self, until: i64) {
        let settle = Instant::now();
        while settle.elapsed() < Duration::from_secs(6) {
            self.frame();
            std::thread::sleep(Duration::from_millis(50));
        }
        for (chart, runs) in self.workspace.charts.iter().zip(&self.runs) {
            let closed = chart.candles.partition_point(|c| c.close_time < until);
            let from = knob("LC_DIGEST_FROM", 0) as i64;
            let from = if from > 0 {
                chart.candles.partition_point(|c| c.open_time < from)
            } else {
                0
            };
            let hashed = from.min(closed)..closed;
            let mut bars = DefaultHasher::new();
            for candle in &chart.candles[hashed.clone()] {
                candle.open_time.hash(&mut bars);
                for value in [
                    candle.open,
                    candle.high,
                    candle.low,
                    candle.close,
                    candle.volume,
                ] {
                    value.to_bits().hash(&mut bars);
                }
            }
            let (mut values, mut count) = (DefaultHasher::new(), 0);
            for study in chart.chart.pine_instances().iter().filter(|s| s.visible) {
                let Some(output) = runs.output(study.id) else {
                    continue;
                };
                for plot in &output.plots {
                    for value in plot.values.iter().take(closed).skip(from) {
                        value.map(f64::to_bits).hash(&mut values);
                        count += usize::from(value.is_some());
                    }
                }
            }
            eprintln!(
                "[digest] {} bars={} from={:?} {:016x} study_values={count} {:016x}",
                chart.symbol,
                hashed.len(),
                chart.candles.get(hashed.start).map(|c| c.open_time),
                bars.finish(),
                values.finish()
            );
        }
    }
}

/// Dated pages of minutes that ask for as many days as a step of 2,000 bars does, right before a
/// longer page of the same series: what a long page that came back short adds.
fn steps_after_a_long_page(history: &[&Request]) -> usize {
    // Symbol, bar length in seconds, regular hours, days.
    let page = |request: &Request| {
        let words: Vec<&str> = request.detail.split(' ').collect();
        let minutes: u64 = words.get(1)?.parse().ok()?;
        let regular = request.detail.ends_with("rth=true");
        let dated = request.detail.contains("keep=false") && words.get(2)?.starts_with("min");
        let days: u64 = words.get(3)?.parse().ok()?;
        dated.then_some((words[0].to_owned(), minutes, regular, days))
    };
    let mut long: HashMap<(String, u64, bool), bool> = HashMap::new();
    let mut steps = 0;
    for (symbol, minutes, regular, days) in history.iter().filter_map(|request| page(request)) {
        let session = if regular { 23_400 } else { 57_600 };
        let step = (2_000 * minutes * 60).div_ceil(session);
        let step = step + 2 + step / 40;
        let after_long = long.entry((symbol, minutes, regular)).or_default();
        steps += usize::from(*after_long && days == step);
        *after_long |= days > step;
    }
    steps
}

/// How busy the process is and how late its threads get their turn.
#[cfg(windows)]
mod load {
    use crate::service::work_queue;
    use std::collections::{BTreeSet, VecDeque};
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, LazyLock, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn OpenThread(access: u32, inherit: i32, id: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn QueryThreadCycleTime(thread: *mut c_void, cycles: *mut u64) -> i32;
        fn QueryProcessCycleTime(process: *mut c_void, cycles: *mut u64) -> i32;
        fn GetCurrentThread() -> *mut c_void;
    }

    const QUERY_LIMITED: u32 = 0x0800;
    const WAKE: Duration = Duration::from_millis(16);
    const LOOK: Duration = Duration::from_millis(5);

    fn thread_cycles(thread: *mut c_void) -> u64 {
        let mut cycles = 0;
        // SAFETY: the pointer is to a live u64, and a handle that is not valid only fails the call.
        unsafe { QueryThreadCycleTime(thread, &raw mut cycles) };
        cycles
    }

    fn process_cycles() -> u64 {
        let mut cycles = 0;
        // SAFETY: the pseudo-handle is always this process and the pointer is to a live u64.
        unsafe { QueryProcessCycleTime(GetCurrentProcess(), &raw mut cycles) };
        cycles
    }

    /// The cycles of a thread that computes for a second, and the threads that run scripts. Found by
    /// giving their queues more small jobs than they have workers.
    static MACHINE: LazyLock<(f64, Vec<u32>)> = LazyLock::new(|| {
        // SAFETY: both calls take nothing or the pseudo-handle of this thread.
        let this = unsafe { GetCurrentThread() };
        let (start, before) = (Instant::now(), thread_cycles(this));
        while start.elapsed() < Duration::from_millis(100) {
            std::hint::spin_loop();
        }
        let a_second = (thread_cycles(this) - before) as f64 / start.elapsed().as_secs_f64();
        let found = Arc::new(Mutex::new(BTreeSet::new()));
        let jobs: Vec<_> = [&work_queue::SCRIPT_HISTORY, &work_queue::SCRIPTS]
            .into_iter()
            .flat_map(|queue| (0..256).map(move |_| queue))
            .map(|queue| {
                let found = found.clone();
                queue.start(None, move || {
                    // SAFETY: it takes nothing.
                    let id = unsafe { GetCurrentThreadId() };
                    found.lock().unwrap().insert(id);
                    std::thread::sleep(Duration::from_millis(1));
                })
            })
            .collect();
        for job in jobs {
            job.wait();
        }
        let threads = found.lock().unwrap().iter().copied().collect();
        (a_second, threads)
    });

    /// Finds the workers before anything is timed.
    pub fn prepare() {
        eprintln!("[load] {} script workers found", MACHINE.1.len());
    }

    #[derive(Default)]
    struct Seen {
        most_scripts: usize,
        script_seconds: f64,
        /// Busy cores over a tenth of a second and over a second.
        cores: [f64; 2],
        process_seconds: f64,
    }

    pub struct Watch {
        stop: Arc<AtomicBool>,
        load: JoinHandle<Seen>,
        late: JoinHandle<Vec<Duration>>,
    }

    impl Watch {
        pub fn start() -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let over = stop.clone();
            let load = std::thread::spawn(move || look(&over));
            let over = stop.clone();
            let late = std::thread::spawn(move || {
                let mut late = Vec::new();
                while !over.load(Ordering::Relaxed) {
                    let asleep = Instant::now();
                    std::thread::sleep(WAKE);
                    late.push(asleep.elapsed().saturating_sub(WAKE));
                }
                late
            });
            Self { stop, load, late }
        }

        pub fn report(self, phase: &str, longest_pass: Duration) {
            self.stop.store(true, Ordering::Relaxed);
            let (seen, mut late) = (self.load.join().unwrap(), self.late.join().unwrap());
            late.sort();
            let ms = |time: Duration| time.as_secs_f64() * 1_000.0;
            eprintln!(
                "[{phase}] load: scripts_at_once={} script_cpu={:.1}s cpu={:.1}s cores_100ms={:.1} cores_1s={:.1} wake_16ms_late_most={:.0}ms wake_16ms_late_p99={:.1}ms late_over_50ms={} longest_update_pass={:.0}ms",
                seen.most_scripts,
                seen.script_seconds,
                seen.process_seconds,
                seen.cores[0],
                seen.cores[1],
                late.last().copied().map_or(0.0, ms),
                late.get(late.len() * 99 / 100).copied().map_or(0.0, ms),
                late.iter()
                    .filter(|late| **late > Duration::from_millis(50))
                    .count(),
                ms(longest_pass),
            );
        }
    }

    fn look(over: &AtomicBool) -> Seen {
        let (a_second, ids) = &*MACHINE;
        // SAFETY: the ids are of workers that never end, and each handle is closed below.
        let threads: Vec<_> = ids
            .iter()
            .map(|id| unsafe { OpenThread(QUERY_LIMITED, 0, *id) })
            .collect();
        let cycles = || {
            threads
                .iter()
                .map(|thread| thread_cycles(*thread))
                .collect()
        };
        let mut seen = Seen::default();
        let (mut at, mut before): (Instant, Vec<u64>) = (Instant::now(), cycles());
        let mut process = VecDeque::from([(at, process_cycles())]);
        let first = process[0].1;
        while !over.load(Ordering::Relaxed) {
            std::thread::sleep(LOOK);
            let (now, after) = (Instant::now(), cycles());
            let whole = now.duration_since(at).as_secs_f64() * a_second;
            let used = after
                .iter()
                .zip(&before)
                .map(|(after, before)| after - before);
            // One that computed for a fifth of the time since the last look.
            let busy = used
                .clone()
                .filter(|used| *used as f64 > whole / 5.0)
                .count();
            seen.most_scripts = seen.most_scripts.max(busy);
            seen.script_seconds += used.sum::<u64>() as f64 / a_second;
            (at, before) = (now, after);
            let total = process_cycles();
            seen.process_seconds = (total - first) as f64 / a_second;
            process.push_back((now, total));
            while now.duration_since(process[0].0) > Duration::from_secs(1) {
                process.pop_front();
            }
            for (most, window) in seen.cores.iter_mut().zip([100, 900]) {
                let window = Duration::from_millis(window);
                let from = process
                    .iter()
                    .rev()
                    .find(|(then, _)| now.duration_since(*then) >= window);
                if let Some((then, cycles)) = from {
                    let time = now.duration_since(*then).as_secs_f64();
                    *most = most.max((total - cycles) as f64 / a_second / time);
                }
            }
        }
        for thread in threads {
            // SAFETY: opened above and not used after this.
            unsafe { CloseHandle(thread) };
        }
        seen
    }
}

#[cfg(not(windows))]
mod load {
    pub fn prepare() {}

    pub struct Watch;

    impl Watch {
        pub fn start() -> Self {
            Self
        }

        pub fn report(self, _: &str, _: std::time::Duration) {}
    }
}

#[test]
#[ignore = "benchmark of its own process, against a fake Gateway on this computer"]
fn open_a_desk_over_the_fake_gateway() {
    let charts = (knob("LC_CHARTS", 10) as usize).clamp(1, NAMES.len().min(DESK.len()));
    let phases = std::env::var("LC_PHASES").unwrap_or_else(|_| "open".into());
    load::prepare();
    let mut desk = Desk::open(charts);
    let all: Vec<usize> = (0..charts).collect();
    let change = |desk: &mut Desk, symbol: &str| {
        let ctx = desk.ctx.clone();
        let chart = &mut desk.workspace.charts[0];
        chart.symbol = symbol.into();
        chart.reload(timeframes()[0], &ctx);
    };
    let switch = |desk: &mut Desk, timeframe: Timeframe| {
        let ctx = desk.ctx.clone();
        desk.workspace.reload_for_timeframe(timeframe, &ctx);
    };
    for phase in phases.split(',') {
        match phase {
            "open" => desk.settle(phase, &all),
            "symbol" => {
                change(&mut desk, NAMES[12]);
                desk.settle(phase, &[0]);
            }
            "return" => {
                change(&mut desk, NAMES[0]);
                desk.settle(phase, &[0]);
            }
            "interval" => {
                switch(&mut desk, Timeframe::MINUTE_30);
                desk.settle(phase, &all);
            }
            "steady" => desk.idle(phase, Duration::from_secs(60)),
            "drop" => {
                desk.fake.disconnect_all();
                desk.idle(phase, Duration::from_secs(20));
            }
            "down" => {
                let address = desk.fake.address().to_string();
                desk.fake.stop();
                desk.idle(phase, Duration::from_secs(knob("LC_DOWN", 60)));
                desk.fake = FakeTws::start(&address).expect("the port is free again");
                Desk::describe(&desk.fake);
                desk.idle("up again", Duration::from_secs(20));
            }
            "refuse" | "refuse-thrice" | "no-lines" => {
                match phase {
                    "refuse" => desk.fake.options().refuse_next = 1,
                    "refuse-thrice" => desk.fake.options().refuse_next = 3,
                    _ => desk.fake.options().no_lines_left = true,
                }
                switch(&mut desk, Timeframe::MINUTE_15);
                desk.settle(phase, &all);
            }
            other => panic!("no phase {other}"),
        }
    }
    if let until @ 1.. = knob("LC_DIGEST", 0) {
        desk.digest(until as i64);
    }
    eprintln!("[activity] {:?}", crate::service::ibkr::activity());
}
