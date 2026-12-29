use super::*;
use local_charts_market_core::calendar::days_from_civil;
use local_charts_market_core::screener::Cap;

#[test]
fn a_weekend_and_a_holiday_keep_the_latest_early_close() {
    let day = days_from_civil(2026, 12, 24);
    assert_eq!(last_closed_day(session::close_ms(day) + 16 * 60_000), day);
    assert_eq!(last_closed_day(session::midnight_ms(day + 2)), day);
    assert_eq!(last_closed_day(session::open_ms(day + 4)), day);
    assert_eq!(
        last_closed_day(session::close_ms(day + 4) + 30 * 60_000),
        day + 4
    );
}

#[test]
fn extended_cache_does_not_reuse_pre_rollover_bars_after_premarket_opens() {
    let day = days_from_civil(2026, 3, 31);
    let pre = session::local_instant(day, session::PRE_MARKET_MS);
    assert!(same_extended_session(pre - 30_000, pre - 1));
    assert!(!same_extended_session(pre - 30_000, pre));
    assert!(same_extended_session(pre, pre + 30_000));
}

#[test]
fn a_short_history_is_unresolved_while_an_observed_failed_rule_is_rejected() {
    let source = DataSource::Yahoo;
    let day = days_from_civil(2026, 3, 31);
    let now = session::close_ms(day) + 30 * 60_000;
    let cache = Cache::default();
    let mut stocks = Vec::new();
    for (ticker, price) in [("SHORT", 100.0), ("CHEAP", 1.0)] {
        let bar = Kline {
            open_time: day * DAY,
            close_time: (day + 1) * DAY - 1,
            open: price,
            high: price,
            low: price,
            close: price,
            volume: 5_000_000.0,
        };
        lock(&cache.0).insert(
            (source, ticker.to_owned(), false),
            (now, Arc::new(vec![bar])),
        );
        stocks.push(Candidate {
            ticker: ticker.into(),
            name: String::new(),
            cap: Cap::Millions(500.0),
        });
    }
    let updates = Arc::new(Mutex::new(Progress::default()));
    let preset = Preset::SixMonths;
    Run {
        screen: Screen {
            universe: Universe::Symbols(source, stocks),
            preset,
            filters: preset.defaults(),
            extended: false,
        },
        cache,
        stopped: Arc::new(AtomicBool::new(false)),
        updates: updates.clone(),
        now,
        notify: Notify::new(|| {}),
    }
    .execute();
    let progress = lock(&updates);
    assert!(progress.completed);
    assert_eq!(progress.checked, 2);
    assert_eq!(progress.unresolved, ["SHORT"]);
    assert_eq!(progress.unavailable, 1);
    assert!(progress.rejected.contains("CHEAP"));
    assert!(!progress.rejected.contains("SHORT"));
}

#[test]
fn mixed_averages_only_need_a_long_read_if_it_can_decide_the_verdict() {
    use local_charts_market_core::screener::{MaRequirement, MaSelection};
    let preset = Preset::Liquid;
    let mut filters = preset.defaults();
    let metric = Metric::MaSelected;
    assert!(filters.set(preset, metric, Some(metric.suggested(preset))));
    let bar = Kline {
        open_time: 0,
        close_time: DAY - 1,
        open: 100.,
        high: 100.,
        low: 100.,
        close: 100.,
        volume: 10.,
    };
    let mut data = Metrics::calculate(&[bar], 6).unwrap();
    data.averages.levels[0] = Some(100.);
    data.averages.levels[1] = Some(100.);
    let mut group = MaSelection {
        mask: (1 << 0) | (1 << 1) | (1 << 11),
        ..Default::default()
    };
    let unnecessary = |_: MovingAverages| -> Result<MovingAverages, ProviderError> {
        panic!("a conclusive result should not wait on long history")
    };
    for requirement in [MaRequirement::Any, MaRequirement::AtLeast(2)] {
        group.requirement = requirement;
        assert!(filters.set_ma_selection(group));
        assert!(matches!(
            resolve_averages(&filters, preset, &mut data, false, unnecessary),
            Ok(true)
        ));
    }
    group.requirement = MaRequirement::All;
    assert!(filters.set_ma_selection(group));
    data.averages.levels[0] = Some(55.);
    assert!(matches!(
        resolve_averages(&filters, preset, &mut data, false, unnecessary),
        Ok(false)
    ));
    data.averages.levels[0] = Some(100.);
    assert!(matches!(
        resolve_averages(&filters, preset, &mut data, true, unnecessary),
        Err(Unresolved::History)
    ));
    assert!(matches!(
        resolve_averages(&filters, preset, &mut data, false, |mut known| {
            known.levels[11] = Some(100.);
            Ok(known)
        }),
        Ok(true)
    ));
    assert_eq!(data.averages.levels[11], Some(100.));
}

#[test]
fn every_thread_of_a_scan_asks_as_the_scan_does() {
    use crate::service::work_queue::{Urgency, urgency, with_urgency};
    let (both, asked) = (std::sync::Barrier::new(2), Mutex::new(Vec::new()));
    with_urgency(Urgency::Background, || {
        side_by_side(2, || {
            both.wait();
            lock(&asked).push(urgency());
        });
    });
    assert_eq!(*lock(&asked), [Urgency::Background; 2]);
}

#[test]
fn a_dropped_job_does_not_start_a_fetch() {
    let stopped = Arc::new(AtomicBool::new(true));
    let progress = Arc::new(Mutex::new(Progress::default()));
    let preset = Preset::Liquid;
    Run {
        screen: Screen {
            universe: Universe::UsStocks,
            preset,
            filters: preset.defaults(),
            extended: false,
        },
        cache: Cache::default(),
        stopped,
        updates: progress.clone(),
        now: 1,
        notify: Notify::new(|| panic!()),
    }
    .execute();
    assert_eq!(lock(&progress).total, 0);
}

#[test]
#[ignore = "requires local Gateway US stock data. Run by itself, separate from simulated Gateway tests"]
fn verify_real_gateway_screen() {
    let connection = super::super::ibkr::Connection {
        host: "127.0.0.1".into(),
        port: Some(4002),
        reserved_lines: 0,
    };
    super::super::ibkr::apply(connection);
    let before = super::super::ibkr::activity();
    let preset = Preset::SixMonths;
    let job = Cache::default().start(
        Screen {
            universe: Universe::UsStocks,
            preset,
            filters: preset.defaults(),
            extended: true,
        },
        Notify::new(|| {}),
    );
    let mut job = job.expect("only one scan in the isolated process");
    let mut status = Progress::default();
    let began = std::time::Instant::now();
    let mut first_hit = None;
    let stop = std::time::Instant::now() + std::time::Duration::from_secs(360);
    while !job.poll(&mut status) {
        if !status.rows.is_empty() && first_hit.is_none() {
            first_hit = Some(began.elapsed());
        }
        assert!(
            std::time::Instant::now() < stop,
            "scan timed out after {} checked",
            status.checked
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    eprintln!("First candidate passing local rules after {first_hit:?}");
    if let Some(failure) = status.error.as_ref() {
        match failure {
            Failure::MissingContact => panic!("no SEC filter requested"),
            Failure::Gateway(msg) => eprintln!("Gateway returned {msg}"),
            Failure::Provider(e) => eprintln!("Historical feed issue: {:?}", e.kind),
            Failure::Interrupted => panic!("worker interrupted"),
        }
    }
    eprintln!(
        "{} candidates, {} checked, {} unavailable, {} matched, {} extended, {} named",
        status.total,
        status.checked,
        status.unavailable,
        status.rows.len(),
        status
            .rows
            .iter()
            .filter(|row| row.extended.day.is_some())
            .count(),
        status
            .rows
            .iter()
            .filter(|r| !r.stock.name.is_empty())
            .count()
    );
    let after = super::super::ibkr::activity();
    assert_eq!(
        after.quotes, before.quotes,
        "a screener never requests market data lines"
    );
    assert_eq!(
        after.live, before.live,
        "a screener never opens chart streams"
    );
    assert!(after.scans - before.scans <= 2);
    assert_eq!(status.pending_averages, 0);
    eprintln!(
        "Scan-only activity: {} scans, {} history requests, {} lookups, 0 quote requests, 0 new streaming bars. {} complete MA grids.",
        after.scans - before.scans,
        after.pages - before.pages,
        after.searches - before.searches,
        status
            .rows
            .iter()
            .filter(|r| r.data.averages.levels.iter().all(Option::is_some))
            .count()
    );
    assert!((1..=LIMIT).contains(&status.total));
    assert_eq!(status.checked, status.total);
    assert!(status.unavailable < status.total);
    for row in &status.rows {
        assert_eq!(row.stock.cap, Cap::AtLeast(300.0));
        assert!(preset.defaults().matches(preset, &row.data, row.stock.cap));
    }
}

#[test]
fn one_ibkr_pass_across_windows_while_other_sources_remain_independent() {
    static BUSY: AtomicBool = AtomicBool::new(false);
    let first = Pass::take(DataSource::Ibkr, &BUSY).unwrap();
    assert!(Pass::take(DataSource::Ibkr, &BUSY).is_none());
    assert!(Pass::take(DataSource::Schwab, &BUSY).is_some());
    assert!(Pass::take(DataSource::Ibkr, &BUSY).is_none());
    drop(first);
    assert!(Pass::take(DataSource::Ibkr, &BUSY).is_some());
}

#[test]
#[ignore = "one read-only historical sample on a signed-in paper Gateway, isolated process only"]
fn verify_long_listed_stock_with_gateway() {
    use super::super::ibkr;
    ibkr::apply(ibkr::Connection {
        host: "127.0.0.1".into(),
        port: Some(4002),
        reserved_lines: 0,
    });
    let before = ibkr::activity();
    let now = crate::clock::now_ms();
    let all = levels::obtain(DataSource::Ibkr, "AAPL", now, None, &[]).expect("AAPL history");
    for index in 0..12 {
        assert!(all.distance(index).is_some(), "missing SMA index {index}");
    }
    let after = ibkr::activity();
    assert_eq!(after.quotes, before.quotes);
    assert_eq!(after.live, before.live);
    assert_eq!(
        levels::obtain(DataSource::Ibkr, "AAPL", now, Some(all), &[]).unwrap(),
        all
    );
    assert_eq!(ibkr::activity().pages, after.pages);
    eprintln!(
        "AAPL: 12 SMA levels with {} historical requests. Cache repeated with no requests.",
        after.pages - before.pages
    );
}

#[test]
fn long_period_daily_studies_defer_to_phase_two_long_history() {
    use local_charts_market_core::screener::Rule;

    let preset = Preset::Liquid;
    assert_eq!(long_history(preset, &preset.defaults()), None);
    for (metric, period) in [
        (Metric::Tema, 100),
        (Metric::Dema, 150),
        (Metric::Adx, 150),
        (Metric::StochRsi, 150),
    ] {
        let mut filters = preset.defaults();
        assert!(filters.set(
            preset,
            metric,
            Some(Rule {
                period,
                ..metric.suggested(preset)
            })
        ));
        assert!(
            metric.required_bars(period) > DEFAULT_DAILY_BARS,
            "{metric:?}"
        );
        assert_eq!(long_history(preset, &filters), Some(18), "{metric:?}");
    }
}
