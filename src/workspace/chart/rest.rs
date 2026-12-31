//! A chart nobody has seen for a while. Its candles are written to the cache on disk; once they are
//! there, the chart is made anew from what a session keeps of it: no candles, meshes, pictures or
//! results of scripts. Drawn again it starts with the candles from disk and asks for the newest.

use super::Chart;
use crate::service::cache::disk::{self, DiskCache, Kind, digest_name};
use crate::service::work_queue::{self, Pending};
use local_charts_market_core::{Kline, Timeframe};

/// What makes a script's results depend on the moment they were worked out in: run again over the
/// same candles it would not say the same.
const ONCE_ONLY: [&str; 9] = [
    "varip",
    "timenow",
    "math.random",
    "barstate.isrealtime",
    "barstate.isnew",
    "calc_on_every_tick",
    "alert(",
    "log.",
    "request.footprint",
];

/// Whether a script says the same again over the same candles.
fn repeats(source: &str) -> bool {
    !ONCE_ONLY.iter().any(|word| source.contains(word))
}

/// The candles of a sleeping chart: where they are, and of which market and interval.
pub(in crate::workspace) struct Shelved {
    disk: &'static DiskCache,
    name: String,
    timeframe: Timeframe,
}

/// Seven numbers of eight bytes to a candle, to the last bit.
const CANDLE: usize = 7 * 8;

fn encode(candles: &[Kline]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(candles.len() * CANDLE);
    for bar in candles {
        for time in [bar.open_time, bar.close_time] {
            bytes.extend_from_slice(&time.to_le_bytes());
        }
        for value in [bar.open, bar.high, bar.low, bar.close, bar.volume] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

fn decode(bytes: &[u8]) -> Option<Vec<Kline>> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(CANDLE) {
        return None;
    }
    let candles: Vec<Kline> = bytes
        .as_chunks::<CANDLE>()
        .0
        .iter()
        .map(|row| {
            let word = |index: usize| {
                let mut word = [0; 8];
                word.copy_from_slice(&row[index * 8..(index + 1) * 8]);
                word
            };
            let value = |index| f64::from_le_bytes(word(index));
            Kline {
                open_time: i64::from_le_bytes(word(0)),
                close_time: i64::from_le_bytes(word(1)),
                open: value(2),
                high: value(3),
                low: value(4),
                close: value(5),
                volume: value(6),
            }
        })
        .collect();
    candles
        .windows(2)
        .all(|pair| pair[0].open_time < pair[1].open_time)
        .then_some(candles)
}

impl Chart {
    /// Whether nothing would be lost if the chart gave up its data now.
    fn can_rest(&self, timeframe: Timeframe) -> bool {
        let read = self
            .series_publisher
            .as_ref()
            .is_some_and(super::service::chart_series::ChartPublisher::has_readers);
        self.is_market()
            && self.shelved.is_none()
            && !self.candles.is_empty()
            && (self.data_timeframe == Some(timeframe)
                || (self.partial == Some(crate::service::metatrader::Opening::Kept)
                    && self.kept_timeframe == Some(timeframe)))
            && !self.borrowed_candles
            && self.pm_series.is_empty()
            && !read
            && self
                .chart
                .pine_instances()
                .iter()
                .all(|instance| repeats(&instance.source))
    }

    /// One step to sleep. Returns whether its candles are still being written.
    pub(in crate::workspace) fn lay_to_rest(&mut self, tab: u64, shared: Timeframe) -> bool {
        self.lay_to_rest_on(disk::global(), tab, shared)
    }

    fn lay_to_rest_on(&mut self, disk: &'static DiskCache, tab: u64, shared: Timeframe) -> bool {
        let timeframe = self.timeframe_in(shared);
        let Some(writing) = &mut self.shelving else {
            if !self.can_rest(timeframe) {
                self.falling_asleep = false;
                return false;
            }
            let name = digest_name(&format!(
                "asleep/{tab}/{}/{:?}/{}/{timeframe:?}/{:?}/{}",
                self.id, self.source, self.symbol, self.shown_session, self.extended_days,
            ));
            // The chart stays whole until the answer, in case it is wanted meanwhile.
            let candles = self.candles.clone();
            let count = candles.len();
            let generation = disk.generation();
            let file = name.clone();
            let job = work_queue::start(None, move || {
                disk.write(Kind::Candles, &file, &encode(&candles), generation)
            });
            self.shelving = Some(Shelving { job, name, count });
            return true;
        };
        let Some(written) = writing.job.poll_or(|| false) else {
            return true;
        };
        self.falling_asleep = false;
        let Some(done) = self.shelving.take() else {
            return false;
        };
        // Not on disk, or more candles since: it stays awake, and tries again when hidden next.
        if written && done.count == self.candles.len() && self.can_rest(timeframe) {
            let mut asleep = Self::from_session(self.persisted(), shared);
            asleep.shelved = Some(Shelved {
                disk,
                name: done.name,
                timeframe,
            });
            *self = asleep;
        }
        false
    }

    #[cfg(test)]
    pub(in crate::workspace) fn is_asleep(&self) -> bool {
        self.shelved.is_some()
    }

    /// Takes the candles from disk for the first frame. Without them, the cache was emptied, the
    /// chart starts as one of a restored session does.
    pub(in crate::workspace) fn wake(&mut self, shared: Timeframe) {
        let Some(shelved) = self.shelved.take() else {
            return;
        };
        if shelved.timeframe != self.timeframe_in(shared) {
            return;
        }
        let candles = shelved
            .disk
            .read(Kind::Candles, &shelved.name)
            .and_then(|stored| decode(&stored.bytes));
        if let Some(candles) = candles {
            self.candles = candles.into();
            self.bump_candles_revision();
            // Disk-cached bars are shown as a warm placeholder until fresh provider data arrives:
            // never published to alerts, never counted down, and marked stale until refreshed.
            self.partial = Some(crate::service::metatrader::Opening::Kept);
            self.kept_timeframe = Some(shelved.timeframe);
            self.data_timeframe = None;
            self.chart.set_timeframe(shelved.timeframe);
            let now = std::time::Instant::now();
            self.timing.restart(now);
            self.timing
                .note_first_visible(super::timing::FirstVisibleKind::Cached, now);
        }
    }
}

/// Candles on their way to disk.
pub(in crate::workspace) struct Shelving {
    job: Pending<bool>,
    name: String,
    count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::ChartWorkspace;
    use crate::workspace::chart::snapshot::select_tests::Rig;
    use std::time::{Duration, Instant};

    impl ChartWorkspace {
        /// Gives a chart these candles and has it fall asleep with them, in a cache of its own that
        /// goes with what is returned.
        pub(crate) fn lay_chart_to_rest(
            &mut self,
            id: u64,
            candles: Vec<Kline>,
        ) -> impl Drop + use<> {
            let (folder, disk) = Folder::new(&format!("tab-{}-{id}", self.id()));
            let shared = self.shared_timeframe;
            let chart = self.charts.iter_mut().find(|chart| chart.id == id).unwrap();
            chart.candles = candles.into();
            chart.data_timeframe = Some(chart.timeframe_in(shared));
            rest(chart, disk, shared);
            assert!(chart.is_asleep());
            folder
        }
    }

    /// A cache in a folder of its own, removed with it.
    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str) -> (Self, &'static DiskCache) {
            let name = format!("lc-asleep-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let cache = Box::leak(Box::new(DiskCache::at(path.clone())));
            (Self(path), cache)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// To sleep, waiting for the disk.
    fn rest(chart: &mut Chart, disk: &'static DiskCache, shared: Timeframe) {
        let start = Instant::now();
        while chart.lay_to_rest_on(disk, 1, shared) {
            assert!(start.elapsed() < Duration::from_secs(20), "never written");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_chart_sleeps_a_hundred_times_and_is_the_same_each_time() {
        let (_folder, disk) = Folder::new("same");
        let mut rig = Rig::new(&["BTCUSDT"]);
        let shared = rig.workspace.shared_timeframe;
        rig.workspace.charts[0].data_timeframe = Some(shared);
        rig.workspace.mark_clean();
        let candles = rig.workspace.charts[0].candles.clone();
        let saved = rig.workspace.charts[0].persisted();
        let mut slowest = Duration::ZERO;
        for _ in 0..100 {
            let chart = &mut rig.workspace.charts[0];
            rest(chart, disk, shared);
            assert!(chart.is_asleep() && chart.candles.is_empty());
            assert_eq!(chart.persisted(), saved);
            assert!(!rig.workspace.is_dirty(), "sleep is no edit");
            let woken = Instant::now();
            let chart = &mut rig.workspace.charts[0];
            chart.wake(shared);
            slowest = slowest.max(woken.elapsed());
            assert_eq!(chart.candles, candles);
            assert!(!chart.is_asleep());
        }
        println!(
            "chart of {} candles: slowest wake {slowest:?}",
            candles.len()
        );
        assert!(slowest < Duration::from_millis(100), "{slowest:?}");
    }

    #[test]
    fn a_chart_that_could_not_be_written_stays_awake() {
        let mut rig = Rig::new(&["BTCUSDT"]);
        let shared = rig.workspace.shared_timeframe;
        let chart = &mut rig.workspace.charts[0];
        chart.data_timeframe = Some(shared);
        let nowhere = Box::leak(Box::new(DiskCache::disabled()));
        rest(chart, nowhere, shared);
        assert!(!chart.is_asleep());
        assert!(!chart.candles.is_empty());
    }

    #[test]
    fn only_a_script_that_says_the_same_again_may_be_run_again() {
        assert!(repeats(
            "//@version=6\nindicator(\"x\")\nplot(ta.sma(close, 20))"
        ));
        for script in [
            "varip int ticks = 0",
            "plot(timenow)",
            "plot(math.random())",
            "alert(\"up\")",
            "log.info(\"x\")",
            "if barstate.isrealtime",
        ] {
            assert!(!repeats(script), "{script}");
        }
    }
}
