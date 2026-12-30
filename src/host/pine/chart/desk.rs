//! Run alone with --features alloc-count --lib desk_heap -- --ignored --nocapture.
//! The allocator measures requested heap bytes, not RSS or GPU resources.
use super::*;
use local_charts_market_core::market::bucket::Grid;
use local_charts_pine::compiler::NoLibraries;
use local_charts_pine::fixtures;
use local_charts_pine::runtime::execution::ExecutionController;
use local_charts_pine::runtime::support::{SecurityDataProvider, SecurityKey};
use local_charts_pine::time::bucket;

const STEP: i64 = 900_000;
const START: i64 = 1_704_067_200_000;
const TF: Timeframe = Timeframe::MINUTE_15;

fn history(n: usize) -> Vec<Kline> {
    let mut bars = fixtures::bars(n, STEP);
    for (i, bar) in bars.iter_mut().enumerate() {
        bar.open_time = START + i as i64 * STEP;
        bar.close_time = bar.open_time + STEP - 1;
    }
    bars
}

/// Enough closed history to warm even the monthly SMA 200.
struct Offline;

impl SecurityDataProvider for Offline {
    fn candles(&self, key: &SecurityKey) -> Option<Vec<Kline>> {
        let mut open = bucket::start(Grid::Utc, START, key.interval);
        let mut bars = fixtures::bars(256, STEP);
        for bar in bars.iter_mut().rev() {
            open = bucket::start(Grid::Utc, open - 1, key.interval);
            bar.open_time = open;
            bar.close_time = bucket::close_time(Grid::Utc, open, key.interval);
        }
        Some(bars)
    }
}

fn controller(source: &str, symbol: &SymbolInfo) -> ExecutionController {
    ExecutionController::new(
        source,
        HashMap::new(),
        symbol.clone(),
        None,
        fixtures::limits(),
        &NoLibraries,
        Some(Box::new(Offline)),
        None,
    )
    .unwrap()
    .with_timeframe(TF)
    .with_theme(ChartTheme::DARK)
    .with_logs()
}

#[cfg(feature = "alloc-count")]
mod heap {
    use super::*;
    use crate::model::study_templates::Starter;
    use crate::model::watchlist::{Watchlist, WatchlistEntry, WatchlistInstrument};
    use local_charts_market_core::{DataSource, InstrumentId};
    use local_charts_pine::alloc_count::{reset_peak, snapshot};

    struct Pane {
        bars: history::ChartBars,
        series: Series,
        scripts: Vec<PineInstance>,
        runs: ChartRuns,
    }

    impl Pane {
        fn frame<'a>(bars: &'a [Kline], series: &Series) -> ChartFrame<'a> {
            ChartFrame {
                bars,
                series: series.clone(),
                theme: ChartTheme::DARK,
                visible_range: None,
                replayed: false,
            }
        }

        fn new(ctx: &egui::Context, ticker: &str, index: usize) -> Self {
            let scripts = Starter::Desk.studies(TF).scripts;
            assert_eq!(scripts.len(), 6);
            let series = Series {
                adjusted_history: None,
                timeframe: Some(TF),
                construction: None,
                bar_seconds: None,
                symbol: SymbolInfo {
                    ticker: ticker.into(),
                    ticker_id: format!("FIXTURE:{ticker}"),
                    ..fixtures::symbol()
                },
            };
            let mut bars = history(5000);
            for bar in &mut bars {
                bar.volume += index as f64;
            }
            let mut runs = ChartRuns::default();
            for script in &scripts {
                assert!(script.inputs.is_empty());
                runs.start(ctx, &Self::frame(&bars, &series), script);
                let mut engine = controller(&script.source, &series.symbol);
                engine.set_replayed(false);
                runs.runs[&script.id].worker.install_fixture(engine);
            }
            Self {
                bars: bars.into(),
                series,
                scripts,
                runs,
            }
        }

        fn poll(&mut self, ctx: &egui::Context, now: i64) -> bool {
            self.bars
                .publish(&self.series.symbol.ticker_id, TF, self.series.symbol.grid);
            self.runs.update_at(
                ctx,
                &Self::frame(&self.bars, &self.series),
                &self.scripts,
                now,
            );
            self.scripts.iter().all(|s| !self.runs.pending(s.id))
        }
    }

    #[test]
    #[ignore = "whole-process allocation counts, run alone"]
    fn desk_heap() {
        let ctx = egui::Context::default();
        let base = snapshot().live;
        reset_peak();
        let mut list = Watchlist::new("Desk");
        for i in 0..12 {
            let ticker = format!("TEST{i}");
            let id = InstrumentId::new(DataSource::Binance, &ticker);
            list.entries
                .push(WatchlistEntry::Instrument(WatchlistInstrument::new(
                    id, &ticker, &ticker,
                )));
        }
        let watch = snapshot().live - base;
        let mut panes: Vec<_> = list
            .instruments()
            .enumerate()
            .map(|(i, row)| Pane::new(&ctx, &row.label, i))
            .collect();
        let close = panes[0].bars.last().unwrap().close_time;
        for (phase, now) in [
            ("load", close - 2000),
            ("tick", close - 1000),
            ("close", close),
            // The costly moment: a new base for every chart, and scripts that
            // run both a close and a first tick.
            ("open", close + 1000),
            ("next tick", close + 2000),
        ] {
            if phase != "load" {
                reset_peak();
            }
            let before = snapshot();
            let start = Instant::now();
            let mut waiting = [true; 12];
            for pane in &mut panes {
                if phase == "open" {
                    let last = pane.bars.last().unwrap();
                    let next = Kline {
                        open_time: last.open_time + STEP,
                        close_time: last.close_time + STEP,
                        open: last.close,
                        high: last.close + 1.,
                        low: last.close - 1.,
                        ..last.clone()
                    };
                    pane.bars.push(next);
                } else if phase.ends_with("tick") {
                    let bar = pane.bars.last_mut().unwrap();
                    bar.close = bar.high;
                    bar.volume += 1.;
                }
            }
            while waiting.contains(&true) {
                for (pane, pending) in panes.iter_mut().zip(&mut waiting) {
                    if *pending {
                        *pending = !pane.poll(&ctx, now);
                    }
                }
                assert!(start.elapsed() < work_queue::JOB_DEADLINE);
                std::thread::yield_now();
            }
            let elapsed = start.elapsed();
            let after = snapshot();
            let (mut chart, mut handed, mut private, mut working, mut computed, mut styled) =
                (0, 0, 0, 0, 0, 0);
            for pane in &panes {
                chart += pane.bars.capacity() * size_of::<Kline>();
                let snapshot = &pane.runs.handed.as_ref().unwrap().bars;
                if !snapshot.shares_buffer(pane.bars.shared()) {
                    handed += snapshot.buffer_bytes();
                }
                let mut plots = 0;
                for run in pane.runs.runs.values() {
                    assert!(run.error.is_none(), "{:?}", run.error);
                    let (bars, results) = run.worker.desk_buffers();
                    private += bars;
                    working += results;
                    let output = &run.output.as_ref().unwrap().output;
                    for p in &output.plots {
                        assert_eq!(p.values.len(), pane.bars.len());
                        assert!(
                            p.values.iter().flatten().any(|v| v.is_finite()),
                            "{:?}",
                            p.title
                        );
                        computed += p.buffer_bytes();
                        plots += 1;
                    }
                    if !Arc::ptr_eq(output, &run.styled) {
                        for p in &run.styled.plots {
                            styled += p.buffer_bytes();
                        }
                    }
                }
                assert_eq!(plots, 17);
            }
            eprintln!(
                "{phase}: {elapsed:?} peak={} settled={} allocated={} watch={watch} chart_bars={chart} handed={handed} controller_bars={private} working_plots={working} computed={computed} styled={styled}",
                after.peak - base,
                after.live - base,
                after.bytes - before.bytes
            );
            if phase == "next tick" {
                // Measure the remaining controller state by releasing it. This includes the
                // compiled programs and request data, but excludes chart and worker scaffolding.
                let before = snapshot().live;
                for pane in &panes {
                    for run in pane.runs.runs.values() {
                        run.worker.drop_fixture();
                    }
                }
                let state = before - snapshot().live - (private + working) as u64;
                eprintln!(
                    "study_state={state} other_host={}",
                    after.live
                        - base
                        - watch
                        - state
                        - (private + working + computed + styled + chart + handed) as u64
                );
            }
        }
        std::hint::black_box(list);
    }
}

/// Drive one script through every kind of update a chart makes: forming candles whose volume
/// and price move, new candles, corrections, trims, older history and replay cuts. `sample`
/// gets the step, the plots' raw bits, the update and the alert events.
fn transcript(
    name: &str,
    source: &str,
    mut sample: impl FnMut(usize, &[Vec<Option<u64>>], &dyn std::fmt::Debug, &dyn std::fmt::Debug),
) -> usize {
    let symbol = fixtures::symbol();
    let mut chart = controller(source, &symbol);
    let mut alert = controller(source, &symbol).with_alert_mode();
    let mut data = history(400);
    let mut seed = 0x6ddc_e113_u32;
    let mut pick = |n: usize| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as usize % n
    };
    let (mut start, mut end) = (40, 350);
    let mut signals = 0;
    let mut snapshot = Arc::<BarSnapshot>::default();
    for step in 0..30 {
        let kind = step % 10;
        match kind {
            0 => {}
            1 => data[end - 1].volume += 1.0,
            // The forming candle trades above its high, then below its low.
            2 => {
                let bar = &mut data[end - 1];
                bar.high += 0.5;
                bar.close = bar.high;
            }
            3 => {
                let bar = &mut data[end - 1];
                bar.low -= 0.5;
                bar.close = bar.low;
            }
            4 => end += 1,
            5 => data[start + pick(end - start - 1)].close += 0.125,
            6 => {
                start += 1 + pick(6);
                end += 1;
            }
            7 => start -= 1 + pick(7),
            8 => end -= 1 + pick(8),
            _ => end += 1 + pick(6),
        }
        let bars = &data[start..end];
        let now = bars.last().unwrap().close_time - 100;
        chart.set_replayed(kind >= 8);
        snapshot = snapshot.updated(bars);
        let update = chart.update_shared(&snapshot, None, now);
        assert!(update.error.is_none(), "{name} {step} {:?}", update.error);
        let events = alert.update_alerts_shared(&snapshot, now, None, kind == 8);
        signals += events.len();
        let bits: Vec<Vec<_>> = update
            .output
            .plots
            .iter()
            .map(|plot| {
                plot.through(plot.ahead.values.len())
                    .into_iter()
                    .map(|v| v.map(f64::to_bits))
                    .collect()
            })
            .collect();
        sample(step, &bits, &update, &events);
    }
    signals
}

fn transcript_sources() -> Vec<(String, String)> {
    use crate::model::{pine::bundled, study_templates::library};
    const SIGNAL: &str = "//@version=6\nindicator(\"Events\")\nplot(bar_index % 5 == 0 ? na : close, offset = 2, show_last = 7)\nalert(str.tostring(close), alert.freq_all)\nalert(\"closed\", alert.freq_once_per_bar_close)";
    let pane = bundled::find(bundled::SYMBOL_PANE).unwrap();
    library()
        .iter()
        .map(|item| (item.code.to_string(), item.source.to_string()))
        .chain([
            (bundled::SYMBOL_PANE.to_string(), pane.source.to_string()),
            ("events".to_string(), SIGNAL.to_string()),
        ])
        .collect()
}

/// Capture with --ignored --nocapture, then compare the "sample " lines byte for byte between
/// builds. Include the entire update (placements, diagnostics, events and logs), plus raw bits
/// for every numeric sample, including off-chart slots.
#[test]
#[ignore = "prints the complete reference transcript for cross-build comparison"]
fn desk_transcript() {
    for (name, source) in transcript_sources() {
        transcript(&name, &source, |step, bits, update, events| {
            println!("sample {name} {step} {bits:?} {update:?} {events:?}")
        });
    }
}

/// The plots' bits and the alert events of the transcript, one hash per script. The recorded
/// ones come from the code before candles and results were shared. When a script or a function
/// it uses changes on purpose, replace its line with the one printed here. Other systems round
/// `exp` and `log` differently in the last bit, so only Windows compares.
#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn bundled_scripts_answer_every_kind_of_update_as_recorded() {
    let mut found = String::new();
    for (name, source) in transcript_sources() {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        let mut before = Vec::new();
        let signals = transcript(&name, &source, |step, bits, _, events| {
            let mut add =
                |word: u64| hash = (hash ^ word).wrapping_mul(0x0100_0000_01b3).rotate_left(29);
            add(step as u64);
            for plot in bits {
                add(plot.len() as u64);
                // A missing value must differ from every number.
                for value in plot {
                    add(u64::from(value.is_some()));
                    add(value.unwrap_or_default());
                }
            }
            format!("{events:?}")
                .bytes()
                .for_each(|byte| add(byte.into()));
            if name == "events" && matches!(step % 10, 2 | 3) {
                assert_ne!(before, bits, "a price move must reach the plot");
            }
            before = bits.to_vec();
        });
        assert!(name != "events" || signals > 0);
        found.push_str(&format!("{name} {hash:016x}\n"));
    }
    let recorded = include_str!("desk_transcript.txt").replace("\r\n", "\n");
    let changed: Vec<_> = found
        .lines()
        .filter(|line| !recorded.lines().any(|known| known == *line))
        .collect();
    assert!(
        changed.is_empty(),
        "not as recorded:\n{}",
        changed.join("\n")
    );
    assert_eq!(found.lines().count(), recorded.lines().count());
}
