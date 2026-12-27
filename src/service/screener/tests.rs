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
        status.rows.len() - status.missing_extended,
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
    let all = levels::obtain(DataSource::Ibkr, "AAPL", now, None).expect("AAPL history");
    for index in 0..12 {
        assert!(all.distance(index).is_some(), "missing SMA index {index}");
    }
    let after = ibkr::activity();
    assert_eq!(after.quotes, before.quotes);
    assert_eq!(after.live, before.live);
    assert_eq!(
        levels::obtain(DataSource::Ibkr, "AAPL", now, Some(all)).unwrap(),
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
