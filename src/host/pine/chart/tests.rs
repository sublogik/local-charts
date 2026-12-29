use super::*;
use crate::host::pine::security_cache::SeriesCache;
use crate::model::pine::script::{LocalScript, ScriptType};
use crate::service::work_queue::wait_until;
use std::time::Duration;

fn candle(open: f64, close: f64) -> Kline {
    Kline {
        open_time: 0,
        close_time: 59_999,
        open,
        high: open.max(close),
        low: open.min(close),
        close,
        volume: 1.0,
    }
}

pub(super) fn hourly(count: usize) -> Vec<Kline> {
    (0..count)
        .map(|index| {
            let close = 100.0 + index as f64;
            Kline {
                open_time: index as i64 * 3_600_000,
                close_time: (index as i64 + 1) * 3_600_000 - 1,
                open: close - 1.0,
                high: close + 1.0,
                low: close - 2.0,
                close,
                volume: 10.0,
            }
        })
        .collect()
}

const PLAIN: &str = "//@version=6\nindicator(\"Plain\", overlay = true)\nplot(close)\n";

fn symbol() -> SymbolInfo {
    SymbolInfo {
        ticker: "TEST".into(),
        ticker_id: "BINANCE:TEST".into(),
        currency: "USD".into(),
        kind: "crypto".into(),
        ..SymbolInfo::default()
    }
}

fn frame<'a>(bars: &'a [Kline], symbol: &SymbolInfo) -> ChartFrame<'a> {
    ChartFrame {
        bars,
        series: Series {
            adjusted_history: None,
            symbol: symbol.clone(),
            timeframe: None,
            construction: None,
            bar_seconds: None,
        },
        theme: ChartTheme::DARK,
        visible_range: None,
        replayed: false,
    }
}

fn frame_in<'a>(bars: &'a [Kline], symbol: &SymbolInfo, timeframe: Timeframe) -> ChartFrame<'a> {
    let mut chart = frame(bars, symbol);
    chart.series.timeframe = Some(timeframe);
    chart
}

/// Updates until the instance's output has drawn something, and returns it.
fn wait_for_plots(
    runs: &mut ChartRuns,
    chart: &ChartFrame<'_>,
    instances: &[PineInstance],
) -> Arc<VisualOutput> {
    let ctx = egui::Context::default();
    let mut drawn = None;
    wait_until("the script never drew", || {
        if let Some((output, ..)) = runs.update(&ctx, chart, instances).pop()
            && !output.plots.is_empty()
        {
            drawn = Some(output);
        }
        drawn.is_some()
    });
    drawn.expect("drawn")
}

/// Updates until the instance's run has a result.
fn wait(runs: &mut ChartRuns, chart: &ChartFrame<'_>, instances: &[PineInstance], id: u64) {
    let ctx = egui::Context::default();
    wait_until(&format!("instance {id} did not finish"), || {
        runs.update(&ctx, chart, instances);
        runs.status(id).is_some()
    });
}

#[test]
fn another_background_runs_again_only_a_script_that_reads_it() {
    let bars = hourly(5);
    let symbol = symbol();
    let reads = "//@version=6\nindicator(\"Reads\", overlay = true)\n\
                 plot(color.r(chart.bg_color))\n";
    let instances = [
        PineInstance::new(1, None, "Plain", PLAIN),
        PineInstance::new(2, None, "Reads", reads),
    ];
    let mut runs = ChartRuns::default();
    let mut chart = frame(&bars, &symbol);
    wait(&mut runs, &chart, &instances, 1);
    wait(&mut runs, &chart, &instances, 2);
    let epochs = |runs: &ChartRuns| [1, 2].map(|id| runs.runs[&id].epoch);
    let [plain, reading] = epochs(&runs);

    chart.theme.background = 0x2e34_40ff;
    let ctx = egui::Context::default();
    runs.update(&ctx, &chart, &instances);
    let [plain_now, reading_now] = epochs(&runs);
    assert_eq!(plain_now, plain, "a script that never asks is left alone");
    assert_ne!(reading_now, reading);
    wait_until("the new background never reached the script", || {
        runs.update(&ctx, &chart, &instances);
        runs.styled_for_tests(2)
            .and_then(|output| output.plots.first())
            .is_some_and(|plot| plot.values.contains(&Some(46.0)))
    });
}

#[test]
fn a_run_is_busy_only_once_it_is_slow() {
    let start = Instant::now();
    assert!(!is_slow(None, start + SHOWN_AFTER * 10));
    assert!(!is_slow(Some(start), start));
    assert!(!is_slow(
        Some(start),
        start + SHOWN_AFTER - Duration::from_millis(1)
    ));
    assert!(is_slow(Some(start), start + SHOWN_AFTER));
}

#[test]
fn pine_revision_changes_for_intrabar_values_viewports_and_close_transition() {
    let first = candle(10.0, 11.0);
    let mut updated = first.clone();
    updated.close = 12.0;
    let base = RunRevision::of(std::slice::from_ref(&first), Some((0, 0)), 0);
    assert_ne!(base, RunRevision::of(&[updated], Some((0, 0)), 0));
    assert_ne!(base, RunRevision::of(std::slice::from_ref(&first), None, 0));
    assert_ne!(base, RunRevision::of(&[first], Some((0, 0)), 60_000));
}

#[test]
fn the_same_bars_are_what_equal_fingerprints_say() {
    let bars = hourly(50);
    assert!(same_bars(&bars, &bars.clone()));
    let mut inner = bars.clone();
    inner[10].volume = 11.0;
    assert!(!same_bars(&bars, &inner));
    assert_ne!(candles_fingerprint(&bars), candles_fingerprint(&inner));
    assert!(!same_bars(&bars, &bars[1..]));
    // Bits, not numbers: a negative zero is another bar, as it is another fingerprint.
    let mut zero = bars.clone();
    zero[0].volume = 0.0;
    let mut negative = bars.clone();
    negative[0].volume = -0.0;
    assert!(!same_bars(&zero, &negative));
    let mut nan = bars.clone();
    nan[0].close = f64::NAN;
    assert!(same_bars(&nan, &nan.clone()));
}

#[test]
fn the_bars_are_copied_and_hashed_again_only_when_they_change() {
    let mut runs = ChartRuns::default();
    let bars = hourly(20);
    let first = Arc::clone(&runs.handed_bars(&bars).bars);
    let again = Arc::clone(&runs.handed_bars(&bars.clone()).bars);
    assert!(
        Arc::ptr_eq(&first, &again),
        "the same bars are handed again"
    );
    let mut inner = bars.clone();
    inner[3].high += 1.0;
    let handed = runs.handed_bars(&inner);
    assert!(!Arc::ptr_eq(&first, &handed.bars));
    assert_eq!(handed.fingerprint, candles_fingerprint(&inner));
}

#[test]
fn a_run_restarts_when_any_bar_changes_and_never_for_the_same_bars() {
    let ctx = egui::Context::default();
    let symbol = symbol();
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let bars = hourly(30);
    wait(&mut runs, &frame(&bars, &symbol), &instances, 1);
    let requested = runs.generation_for_tests(1).unwrap();
    runs.update(&ctx, &frame(&bars.clone(), &symbol), &instances);
    assert_eq!(runs.generation_for_tests(1), Some(requested));
    // A change behind the newest bar is a change of data too, as it was with every bar hashed.
    let mut inner = bars.clone();
    inner[5].close += 0.5;
    runs.update(&ctx, &frame(&inner, &symbol), &instances);
    assert_eq!(runs.generation_for_tests(1), Some(requested + 1));
}

#[test]
fn a_chart_with_no_visible_script_keeps_no_runs_and_no_bars() {
    let ctx = egui::Context::default();
    let symbol = symbol();
    let mut runs = ChartRuns::default();
    let mut instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let bars = hourly(10);
    runs.update(&ctx, &frame(&bars, &symbol), &instances);
    assert!(runs.handed.is_some() && runs.generation_for_tests(1).is_some());
    instances[0].visible = false;
    assert!(
        runs.update(&ctx, &frame(&bars, &symbol), &instances)
            .is_empty()
    );
    assert!(runs.handed.is_none() && runs.generation_for_tests(1).is_none());
    assert!(!runs.busy(1, Instant::now()));
}

#[test]
fn a_restart_is_a_new_epoch_and_keeps_the_last_valid_output_up() {
    let symbol = symbol();
    let mut runs = ChartRuns::default();
    let bars = hourly(30);
    let mut instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    wait(&mut runs, &frame(&bars, &symbol), &instances, 1);
    let epoch = runs.logs(1).unwrap().epoch;
    assert!(runs.has_valid_output(1));
    instances[0].source =
        "//@version=6\nindicator(\"Broken\", overlay = true)\nplot(close / na_function())\n".into();
    let ctx = egui::Context::default();
    let shown = runs.update(&ctx, &frame(&bars, &symbol), &instances);
    assert_eq!(
        shown.len(),
        1,
        "the old output stays while the new run goes"
    );
    assert!(runs.logs(1).unwrap().epoch > epoch);
}

#[test]
fn output_of_another_timeframe_is_never_shown_over_the_new_bars() {
    let ctx = egui::Context::default();
    let symbol = symbol();
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let hours = hourly(30);
    let drawn = wait_for_plots(
        &mut runs,
        &frame_in(&hours, &symbol, Timeframe::HOUR_1),
        &instances,
    );
    assert_eq!(drawn.bar_count, 30);
    assert!(runs.has_valid_output(1));

    // The next frame is the new timeframe's first: what the hourly run drew is not of these bars.
    let days = hourly(8);
    let in_days = frame_in(&days, &symbol, Timeframe::DAY_1);
    let shown = runs.update(&ctx, &in_days, &instances);
    assert_eq!(shown.len(), 1, "the script keeps its place on the chart");
    assert!(shown[0].0.plots.is_empty() && shown[0].0.bar_count == 0);
    assert!(shown[0].0.overlay, "and where it draws");
    assert!(!runs.has_valid_output(1));
    assert!(
        runs.status(1).is_none() && runs.output(1).is_none(),
        "what stands in for the output is not a result"
    );
    assert_eq!(
        runs.style_rows(1).map(|rows| rows.len()),
        Some(1),
        "what the script lets one restyle does not depend on the bars"
    );

    let redrawn = wait_for_plots(&mut runs, &in_days, &instances);
    assert_eq!(redrawn.bar_count, 8);
    assert_eq!(
        runs.status(1).map(|status| status.output.bar_count),
        Some(8)
    );
}

#[test]
fn a_status_is_only_given_for_the_script_inputs_and_bars_it_was_computed_from() {
    let symbol = symbol();
    let bars = hourly(30);
    let mut runs = ChartRuns::default();
    let instance = PineInstance::new(1, None, "Plain", PLAIN);
    let hours = frame_in(&bars, &symbol, Timeframe::HOUR_1);
    wait_for_plots(&mut runs, &hours, std::slice::from_ref(&instance));
    assert!(runs.status_of(&instance, &hours.series).is_some());

    // The chart or the instance changed and no frame has drawn it since.
    let days = frame_in(&bars, &symbol, Timeframe::DAY_1);
    assert!(runs.status_of(&instance, &days.series).is_none());
    let edited = PineInstance::new(1, None, "Plain", &format!("{PLAIN}\n"));
    assert!(runs.status_of(&edited, &hours.series).is_none());
    let mut reconfigured = instance.clone();
    reconfigured
        .inputs
        .insert("len".into(), StoredInput::Int(2));
    assert!(runs.status_of(&reconfigured, &hours.series).is_none());
}

#[test]
fn output_of_another_market_or_chart_type_is_never_shown_either() {
    let ctx = egui::Context::default();
    let bars = hourly(30);
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let first = symbol();
    wait_for_plots(
        &mut runs,
        &frame_in(&bars, &first, Timeframe::HOUR_1),
        &instances,
    );
    let other_market = SymbolInfo {
        ticker_id: "OKX:TEST".into(),
        ..symbol()
    };
    let shown = runs.update(
        &ctx,
        &frame_in(&bars, &other_market, Timeframe::HOUR_1),
        &instances,
    );
    assert!(shown[0].0.plots.is_empty());

    wait_for_plots(
        &mut runs,
        &frame_in(&bars, &other_market, Timeframe::HOUR_1),
        &instances,
    );
    let heikin_ashi = SymbolInfo {
        chart: crate::model::ChartKind::HeikinAshi,
        ..other_market
    };
    let shown = runs.update(
        &ctx,
        &frame_in(&bars, &heikin_ashi, Timeframe::HOUR_1),
        &instances,
    );
    assert!(shown[0].0.plots.is_empty());
}

#[test]
fn the_same_series_keeps_its_output_through_new_bars() {
    let ctx = egui::Context::default();
    let symbol = symbol();
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let bars = hourly(30);
    wait_for_plots(
        &mut runs,
        &frame_in(&bars, &symbol, Timeframe::HOUR_1),
        &instances,
    );
    // A live tick or an older page changes the bars, not what they are: no flash.
    let more = hourly(31);
    let shown = runs.update(
        &ctx,
        &frame_in(&more, &symbol, Timeframe::HOUR_1),
        &instances,
    );
    assert_eq!(shown[0].0.bar_count, 31);
    assert_eq!(
        plotted(&shown[0].0),
        (0..30).collect::<Vec<_>>(),
        "the new bar has nothing on it until the script runs"
    );
    assert!(runs.has_valid_output(1));
}

#[test]
fn the_pane_stays_through_switches_no_run_has_answered_yet() {
    let ctx = egui::Context::default();
    let symbol = symbol();
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let bars = hourly(30);
    wait_for_plots(
        &mut runs,
        &frame_in(&bars, &symbol, Timeframe::HOUR_1),
        &instances,
    );
    // Both switches land before the worker of the first could have been polled again.
    for timeframe in [Timeframe::HOUR_4, Timeframe::DAY_1] {
        let shown = runs.update(&ctx, &frame_in(&bars, &symbol, timeframe), &instances);
        assert_eq!(shown.len(), 1, "the script keeps its place on the chart");
        assert!(shown[0].0.plots.is_empty() && shown[0].0.overlay);
    }
}

#[test]
fn output_of_another_construction_is_never_shown_either() {
    let ctx = egui::Context::default();
    let symbol = symbol();
    let bars = hourly(30);
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let broken_into = |lines| {
        let mut chart = frame_in(&bars, &symbol, Timeframe::HOUR_1);
        chart.series.construction = Some(Construction::LineBreak { lines });
        chart
    };
    wait_for_plots(&mut runs, &broken_into(3), &instances);
    let shown = runs.update(&ctx, &broken_into(5), &instances);
    assert!(shown[0].0.plots.is_empty());
}

#[test]
fn stored_output_is_only_handed_out_for_the_series_it_was_drawn_on() {
    let symbol = symbol();
    let bars = hourly(30);
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let hours = frame_in(&bars, &symbol, Timeframe::HOUR_1);
    wait_for_plots(&mut runs, &hours, &instances);
    assert!(
        !runs.last_outputs(&instances, &hours.series, &bars)[0]
            .0
            .plots
            .is_empty()
    );

    // A snapshot of a chart that changed timeframe and was not drawn since.
    let days = frame_in(&bars, &symbol, Timeframe::DAY_1);
    let stored = runs.last_outputs(&instances, &days.series, &bars);
    assert_eq!(stored.len(), 1);
    assert!(stored[0].0.plots.is_empty() && stored[0].0.overlay);
}

/// Fails on the sixth bar, after drawing a label on the third.
const HALTS: &str = "//@version=6\nindicator(\"Halts\", overlay = true)\n\
    if bar_index == 2\n    label.new(bar_index, high, \"here\")\n\
    if bar_index == 5\n    runtime.error(\"stop\")\n\
    plot(close)\n";

/// What the chart draws of the instance, once its run has answered.
fn drawn_after_run(
    runs: &mut ChartRuns,
    chart: &ChartFrame<'_>,
    instances: &[PineInstance],
) -> Arc<VisualOutput> {
    wait(runs, chart, instances, 1);
    runs.update(&egui::Context::default(), chart, instances)
        .pop()
        .expect("the script keeps its place on the chart")
        .0
}

/// The chart bars a plot has a value on.
fn plotted(output: &VisualOutput) -> Vec<usize> {
    output.plots[0]
        .values
        .iter()
        .enumerate()
        .filter_map(|(bar, value)| value.map(|_| bar))
        .collect()
}

#[test]
fn what_a_stopped_run_drew_stays_on_the_bars_it_ran_over() {
    let symbol = symbol();
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Halts", HALTS)];
    let bars = hourly(30);
    let chart = frame_in(&bars, &symbol, Timeframe::HOUR_1);
    let drawn = drawn_after_run(&mut runs, &chart, &instances);

    assert_eq!(runs.status(1).unwrap().output.bar_count, 5, "five bars ran");
    assert_eq!(drawn.bar_count, 30, "laid on all the chart's bars");
    assert_eq!(plotted(&drawn), [0, 1, 2, 3, 4]);
    assert_eq!(drawn.labels[0].x, 2);
    assert_eq!(
        runs.last_outputs(&instances, &chart.series, &bars)[0].0,
        drawn,
        "and so in a snapshot"
    );
}

#[test]
fn output_follows_its_bars_while_the_next_run_is_pending() {
    let symbol = symbol();
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let bars = hourly(40);
    let recent = &bars[10..39];
    wait_for_plots(
        &mut runs,
        &frame_in(recent, &symbol, Timeframe::HOUR_1),
        &instances,
    );
    // Older history is paged in and a new bar opens before the script has run again. The run's
    // output is still the 29 bars it saw, now in the middle of the chart's.
    let stored = runs.last_outputs(
        &instances,
        &frame_in(&bars, &symbol, Timeframe::HOUR_1).series,
        &bars,
    );
    assert_eq!(stored[0].0.bar_count, 40);
    assert_eq!(plotted(&stored[0].0), (10..39).collect::<Vec<_>>());

    // The oldest bars leave the chart: what was drawn on them goes with them.
    let trimmed = runs.last_outputs(
        &instances,
        &frame_in(&bars[20..], &symbol, Timeframe::HOUR_1).series,
        &bars[20..],
    );
    assert_eq!(plotted(&trimmed[0].0), (0..19).collect::<Vec<_>>());
}

#[test]
fn output_stays_on_its_candles_when_others_appear_among_them() {
    let symbol = symbol();
    let mut runs = ChartRuns::default();
    let instances = vec![PineInstance::new(1, None, "Plain", PLAIN)];
    let bars = hourly(20);
    let gapped: Vec<Kline> = bars[..8].iter().chain(&bars[12..]).cloned().collect();
    let chart = frame_in(&gapped, &symbol, Timeframe::HOUR_1);
    wait_for_plots(&mut runs, &chart, &instances);

    // The gap is filled before the script has run again.
    let filled = runs.last_outputs(&instances, &chart.series, &bars);
    let expected: Vec<usize> = (0..8).chain(12..20).collect();
    assert_eq!(plotted(&filled[0].0), expected);

    // Every candle replaced by others: nothing of the output is of these.
    let other: Vec<Kline> = bars
        .iter()
        .map(|bar| Kline {
            open_time: bar.open_time + 1,
            ..bar.clone()
        })
        .collect();
    let replaced = runs.last_outputs(&instances, &chart.series, &other);
    assert!(replaced[0].0.plots.is_empty());
}

#[test]
fn a_script_whose_series_did_not_come_starts_over_by_itself_ever_later() {
    let ctx = egui::Context::default();
    let bars = hourly(20);
    let chart = frame(&bars, &symbol());
    let source = "//@version=6\nindicator(\"Lost\")\nplot(request.security(\"NOWHERE:NOTHING\", \"D\", close))\n";
    let instances = [PineInstance::new(1, None, "Lost", source)];
    let mut runs = ChartRuns::default();
    let fail = |runs: &mut ChartRuns| {
        wait_until("the script failed", || {
            runs.update(&ctx, &chart, &instances);
            !runs.pending(1) && runs.error(1).is_some()
        });
        let run = &runs.runs[&1];
        assert_eq!(run.error.as_ref().unwrap().code, NO_SERIES);
        (run.epoch, run.unserved.expect("it starts over"))
    };
    let (first, (failures, due)) = fail(&mut runs);
    assert_eq!(failures, 1);
    runs.update(&ctx, &chart, &instances);
    assert_eq!(runs.runs[&1].epoch, first, "not before its time");
    assert!(due > Instant::now());
    runs.runs.get_mut(&1).unwrap().unserved = Some((failures, Instant::now()));
    let (second, (failures, later)) = fail(&mut runs);
    assert!(second > first);
    assert_eq!(failures, 2);
    assert!(later > due, "it asks less often each time");

    // One that failed by itself stays stopped.
    let broken = "//@version=6\nindicator(\"Broken\")\nif bar_index == 3\n    runtime.error(\"no\")\nplot(close)\n";
    let instances = [PineInstance::new(1, None, "Broken", broken)];
    wait_until("the script failed", || {
        runs.update(&ctx, &chart, &instances);
        !runs.pending(1) && runs.error(1).is_some_and(|error| error.code != NO_SERIES)
    });
    assert!(runs.runs[&1].unserved.is_none());
}

#[test]
fn a_run_releases_its_series_when_its_script_or_chart_goes() {
    let cache = SeriesCache::default();
    let ctx = egui::Context::default();
    let bars = hourly(20);
    let chart = frame(&bars, &symbol());
    let instances = [PineInstance::new(1, None, "Plain", PLAIN)];
    let mut runs = ChartRuns::default();
    let seed = |runs: &ChartRuns| {
        let held = runs.held_series_for_tests(1).expect("a run");
        cache.seed(&held, "OKX:ETH-USDT");
    };

    // A worker lets go of what its run did not ask for, so the first one is done before the seed.
    wait(&mut runs, &chart, &instances, 1);
    seed(&runs);
    assert_eq!(cache.live(), 1);
    runs.remove(1);
    // A worker still busy keeps the series until it is done.
    wait_until("the removed script kept its series", || cache.live() == 0);

    runs.update(&ctx, &chart, &instances);
    seed(&runs);
    drop(runs);
    wait_until("the removed chart kept its series", || cache.live() == 0);
}

#[test]
fn a_restarted_run_keeps_the_series_until_it_has_run() {
    let cache = SeriesCache::default();
    let ctx = egui::Context::default();
    let bars = hourly(20);
    let instances = [PineInstance::new(1, None, "Plain", PLAIN)];
    let mut runs = ChartRuns::default();
    // Its worker lets go of what the run did not ask for, so it is done before the seed.
    wait(&mut runs, &frame(&bars, &symbol()), &instances, 1);
    cache.seed(
        &runs.held_series_for_tests(1).expect("a run"),
        "OKX:ETH-USDT",
    );

    // Another timeframe: a new run, which this script asks nothing for. Started without bars
    // to run over, since its worker releases the series as soon as it has run.
    let chart = frame_in(&bars, &symbol(), Timeframe::HOUR_1);
    runs.start(&ctx, &chart, &instances[0]);
    assert_eq!(cache.live(), 1, "not released before the new run has run");
    wait_until("the replaced run's series was never released", || {
        runs.update(&ctx, &chart, &instances);
        cache.live() == 0
    });
}

#[test]
fn a_saved_library_runs_its_importers_again() {
    let bars = hourly(5);
    let symbol = symbol();
    let publish = |value: u32| {
        LibraryRegistry::publish(&[LocalScript {
            id: "chart-run-lib".into(),
            name: "ChartRunLib".into(),
            script_type: ScriptType::Library,
            source: format!(
                "//@version=6\nlibrary(\"ChartRunLib\")\nexport value() =>\n    {value}\n"
            ),
            latest_revision_id: None,
            created_at_ms: 0,
            modified_at_ms: 0,
            is_favorite: false,
            compile_record: None,
        }]);
    };
    publish(1);
    let importer = "//@version=6\nindicator(\"Imports\")\n\
                    import me/ChartRunLib/1 as lib\nplot(lib.value())\n";
    let instances = [PineInstance::new(1, None, "Imports", importer)];
    let mut runs = ChartRuns::default();
    let chart = frame(&bars, &symbol);
    wait(&mut runs, &chart, &instances, 1);
    let epoch = runs.runs[&1].epoch;

    publish(2);
    runs.update(&egui::Context::default(), &chart, &instances);
    assert!(runs.runs[&1].epoch > epoch);
}

#[test]
fn a_late_first_history_plot_only_previews_unchanged_closed_bars() {
    let ctx = egui::Context::default();
    let symbol = symbol();
    let original = Arc::new(hourly(12));
    let mut current = hourly(13);
    current[11].close += 0.5;
    let chart = frame_in(&current, &symbol, Timeframe::HOUR_1);
    // Produce a real plot offline. No request is submitted for the bundled history script.
    let source = PineInstance::new(1, None, "Local", PLAIN);
    let plot = wait_for_plots(
        &mut ChartRuns::default(),
        &frame(&original, &symbol),
        std::slice::from_ref(&source),
    );
    let sma = include_str!("../../../model/chart/ib_desk/averages.pine").replace("PERIOD", "W");
    let mut instances = [PineInstance::new(1, None, "SMA 1W", &sma)];
    let mut runs = ChartRuns::default();
    runs.start(&ctx, &chart, &instances[0]);
    let run = runs.runs.get_mut(&1).unwrap();
    run.busy_since = Some(Instant::now());
    run.preview_history((*plot).clone(), Arc::clone(&original), &current);
    let shown = runs.last_outputs(&instances, &chart.series, &current);
    assert_eq!(plotted(&shown[0].0), (0..11).collect::<Vec<_>>());
    assert!(runs.pending(1));
    assert!(runs.status(1).is_none() && runs.computed(1).is_none());
    assert!(!runs.has_valid_output(1));

    let mut corrected = current.clone();
    corrected[0].volume += 1.;
    assert!(
        runs.last_outputs(&instances, &chart.series, &corrected)[0]
            .0
            .plots
            .is_empty()
    );
    let mut changed = chart.series.clone();
    changed.symbol.ticker_id = "IBKR:OTHER".into();
    assert!(
        runs.last_outputs(&instances, &changed, &current)[0]
            .0
            .plots
            .is_empty()
    );
    instances[0]
        .inputs
        .insert("len1".into(), StoredInput::Int(25));
    assert!(
        runs.last_outputs(&instances, &chart.series, &current)[0]
            .0
            .plots
            .is_empty()
    );
    runs.start(&ctx, &chart, &instances[0]);
    assert!(runs.runs[&1].preview.is_none());

    // A custom script with the same display name might use lookahead or draw in the future.
    let edited = PineInstance::new(1, None, "SMA 1W", PLAIN);
    runs.start(&ctx, &chart, &edited);
    let run = runs.runs.get_mut(&1).unwrap();
    run.preview_history((*plot).clone(), original, &current);
    assert!(run.preview.is_none());
}

#[test]
fn moving_tables_restyles_without_restarting_or_mutating_the_script() {
    let ctx = egui::Context::default();
    let bars = hourly(10);
    let symbol = symbol();
    let chart = frame(&bars, &symbol);
    let mut runs = ChartRuns::default();
    let source = "//@version=6\nindicator(\"Panel\", overlay=true)\nvar t = table.new(position.top_right, 1, 1)\nif barstate.islast\n    table.cell(t, 0, 0, \"Ready\")\nplot(close)\n";
    let mut instances = [PineInstance::new(7, None, "Panel", source)];
    let original = wait_for_plots(&mut runs, &chart, &instances);
    let generation = runs.generation_for_tests(7);
    assert_eq!(original.tables.len(), 1);
    instances[0].tables_below = true;
    let moved = runs.update(&ctx, &chart, &instances);
    assert_eq!(moved.len(), 1);
    assert!(moved[0].0.tables.is_empty());
    assert_eq!(moved[0].0.plots, original.plots);
    assert_eq!(runs.output(7).unwrap().tables[0].cells[0].text, "Ready");
    assert!(
        runs.last_outputs(&instances, &chart.series, &bars)[0]
            .0
            .tables
            .is_empty()
    );
    instances[0].tables_below = false;
    assert_eq!(
        runs.last_outputs(&instances, &chart.series, &bars)[0]
            .0
            .tables
            .len(),
        1
    );
    let restored = runs.update(&ctx, &chart, &instances);
    assert_eq!(restored[0].0.tables.len(), 1);
    assert_eq!(runs.generation_for_tests(7), generation);
}

#[test]
fn company_data_restarts_only_readers_and_obeys_publication_and_instrument_boundaries() {
    use degenview_fundamentals::{Dataset, MetricId, PeriodKind, Slot, Snapshot, testing};
    use local_charts_market_core::{DataSource, InstrumentId};
    let facts = testing::annual_facts(&[("Revenues", &[(2022, 80.), (2023, 100.)])]);
    let next = facts.series(MetricId::Revenue, PeriodKind::Year)[1]
        .first
        .public_ms;
    let snapshot = Snapshot {
        facts: Slot {
            data: Some(Dataset {
                value: Arc::new(facts),
                fetched_at_ms: next + 1,
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bars = hourly(3);
    for bar in &mut bars {
        bar.open_time += next - 3_600_000;
        bar.close_time += next - 3_600_000;
    }
    let instrument = InstrumentId::new(DataSource::Ibkr, "AAPL");
    let stock = SymbolInfo {
        ticker: instrument.symbol.clone(),
        ticker_id: format!(
            "{}:{}",
            instrument.source.watchlist_slug(),
            instrument.symbol
        ),
        kind: "stock".into(),
        ..symbol()
    };
    let chart = frame_in(&bars, &stock, Timeframe::HOUR_1);
    let reads = r#"//@version=6
indicator("Statements")
plot(request.financial(syminfo.tickerid, "TOTAL_REVENUE", "FY"))"#;
    let instances = [
        PineInstance::new(1, None, "Plain", PLAIN),
        PineInstance::new(2, None, "Reader", reads),
    ];
    let mut runs = ChartRuns::default();
    wait(&mut runs, &chart, &instances, 1);
    wait(&mut runs, &chart, &instances, 2);
    let plain = runs.runs[&1].epoch;
    let reader = runs.runs[&2].epoch;
    runs.set_company(&instrument, Some(&snapshot));
    wait(&mut runs, &chart, &instances, 2);
    assert_eq!(runs.runs[&1].epoch, plain);
    assert_ne!(runs.runs[&2].epoch, reader);
    assert_eq!(
        runs.output(2).unwrap().plots[0].values,
        [Some(80.), Some(100.), Some(100.)]
    );
    runs.set_company(&instrument, Some(&snapshot.clone()));
    assert!(runs.output(2).is_some());
    runs.set_company(
        &InstrumentId::new(DataSource::Ibkr, "MSFT"),
        Some(&snapshot),
    );
    assert!(runs.company_for(&stock, reads).is_none());
    assert!(runs.output(2).is_none());
}
