//! One process per sample. Seed three fixed price charts with the fake Trader
//! Workstation, then poll the real chart workers exactly as a view would. Report
//! first useful values separately from provider-bound work. No absolute time
//! assertions: a busy build machine is not an indicator regression.
use super::*;
use crate::model::study_templates::Starter;
use crate::service::chart_fixture::{CONTINUOUS, Desk, SYMBOL};
use local_charts_market_core::DataSource;
use local_charts_market_core::market::session::SessionMode;
use std::time::Duration;

#[test]
#[ignore = "offline profile with real Gateway pacing and a loopback fake TWS"]
fn offline_three_chart_desk() {
    profile(SYMBOL, 36);
}

#[test]
#[ignore = "offline continuous history with the fake TWS's finite 4000 calendar days"]
fn offline_continuous_desk() {
    // A continuous series cannot page backwards past the snapshot. The
    // fixture has 100, but fewer than 200, months. No invented long average.
    profile(CONTINUOUS, 33);
}

fn profile(ticker: &'static str, expected_plots: usize) {
    const PANES: [(Timeframe, usize); 3] = [
        (Timeframe::MINUTE_1, 520),
        (Timeframe::MINUTE_15, 275),
        (Timeframe::DAY_1, 260),
    ];
    let ctx = egui::Context::default();
    let desk = Desk::start(ticker);
    let symbol = SymbolInfo::of_market(DataSource::Ibkr, ticker, SessionMode::Regular);
    // Resolve first so a future spelling change cannot send the probe to another venue.
    let market = super::super::resolve_symbol(&symbol.ticker_id).expect("synthetic future");
    assert_eq!(market.source(), DataSource::Ibkr);
    assert_eq!(market.as_str(), ticker);
    let opened = Instant::now();
    let mut panes = PANES.map(|(tf, size)| {
        let scripts = Starter::Desk.studies(tf).scripts;
        let pending = vec![true; scripts.len()];
        (
            tf,
            desk.chart(tf, size),
            scripts,
            pending,
            ChartRuns::default(),
        )
    });
    let initial = desk.wire_count();
    let scripts: usize = panes.iter().map(|(_, _, s, _, _)| s.len()).sum();
    assert_eq!(
        scripts, 19,
        "Desk has six studies intraday and adds ADR on the daily chart"
    );
    let mut local_left = panes
        .iter()
        .flat_map(|(_, _, s, _, _)| s)
        .filter(|script| !script.source.contains("request."))
        .count();
    let mut left = scripts;
    let mut first_overlay = None;
    let mut first_local = None;
    let mut last_local = None;
    let mut averages = 0;
    let mut failed = vec![];
    let mut results = vec![];
    let start = Instant::now();
    while left > 0 && start.elapsed() < Duration::from_secs(120) {
        for (tf, bars, studies, pending, runs) in &mut panes {
            if !pending.contains(&true) {
                continue;
            }
            let chart = ChartFrame {
                bars,
                series: Series {
                    adjusted_history: None,
                    symbol: symbol.clone(),
                    timeframe: Some(*tf),
                    construction: None,
                    bar_seconds: None,
                },
                theme: ChartTheme::DARK,
                visible_range: None,
                replayed: false,
            };
            runs.update(&ctx, &chart, studies);
            for (study, waiting) in studies.iter().zip(pending) {
                if !*waiting {
                    continue;
                }
                let Some(status) = runs.status(study.id) else {
                    continue;
                };
                let elapsed = start.elapsed();
                *waiting = false;
                left -= 1;
                let local = !study.source.contains("request.");
                let populated = status
                    .output
                    .plots
                    .iter()
                    .filter(|p| p.values.iter().rev().flatten().any(|n| n.is_finite()))
                    .count();
                // Daily Session VWAP deliberately plots na. Never time an empty
                // placement, compile error or failed request as a useful plot.
                let blank_vwap = *tf == Timeframe::DAY_1 && study.name == "Session VWAP";
                if status.error.is_some() || (populated == 0 && !blank_vwap) {
                    failed.push(format!("{} {} {:?}", tf.label(), study.name, status.error));
                }
                if local {
                    local_left -= 1;
                    if populated != 0 && status.error.is_none() {
                        first_local.get_or_insert(elapsed);
                        if matches!(study.name.as_str(), "EMA 8 12 21" | "Session VWAP") {
                            first_overlay.get_or_insert(elapsed);
                        }
                    }
                    if local_left == 0 {
                        last_local = Some(elapsed);
                    }
                } else if study.name.starts_with("SMA ") {
                    averages += populated;
                }
                results.push((
                    elapsed,
                    tf.label().to_string(),
                    study.name.clone(),
                    populated,
                ));
            }
        }
        if left != 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    let finish = start.elapsed();
    for (elapsed, tf, name, populated) in results {
        eprintln!("desk: {tf:>3} {name:<14} {elapsed:>11.2?} plots={populated}");
    }
    eprintln!(
        "desk: prices={:.2?} first_local={first_local:.2?} first_overlay={first_overlay:.2?} all_local={last_local:.2?} studies={finish:.2?} complete={:.2?} sma_plots={averages}/36 unfinished={left}",
        start.duration_since(opened),
        start.duration_since(opened) + finish
    );
    desk.report(initial);
    assert_eq!(left, 0, "workers still pending after two minutes");
    assert!(failed.is_empty(), "no useful output for {failed:?}");
    assert!(first_overlay.is_some());
    assert_eq!(
        averages, expected_plots,
        "show exactly the SMA plots supported by the synthetic history"
    );
}
