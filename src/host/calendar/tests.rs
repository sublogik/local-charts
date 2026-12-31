use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Runs `frames` of a window asking for the releases through `fetch`, until an answer is held.
fn ask(
    host: &CalendarHost,
    asked: &mut Asked<Vec<EconomicEvent>>,
    calls: &Arc<AtomicUsize>,
) -> Calendar {
    let ctx = egui::Context::default();
    let count = Arc::clone(calls);
    host.ask(&ctx, now_ms(), asked, releases_due, move || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    })
}

#[test]
fn one_request_is_under_way_at_a_time_and_a_fresh_answer_is_not_asked_again() {
    let host = CalendarHost::default();
    let mut asked = Asked::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let started = std::time::Instant::now();
    while !ask(&host, &mut asked, &calls).answered {
        assert!(started.elapsed() < Duration::from_secs(10), "no answer");
        std::thread::sleep(Duration::from_millis(5));
    }
    for _ in 0..3 {
        let known = ask(&host, &mut asked, &calls);
        assert!(known.answered && known.error.is_none());
    }
    assert!(asked.pending.is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn reminder_and_panel_share_the_all_impact_week_and_failed_schedules_are_not_delivered() {
    let host = CalendarHost::default();
    let ctx = egui::Context::default();
    let now = now_ms();
    let monday = 21_000;
    {
        let mut state = lock(&host.state);
        let week = state.weeks.entry(monday).or_default();
        week.held.take_releases(Ok(Vec::new()), now);
    }
    let events = host.reminder_week(&ctx, monday).unwrap();
    assert!(Arc::ptr_eq(&events, &host.week(&ctx, monday).events));
    {
        let mut state = lock(&host.state);
        assert!(!state.marks.held.answered && state.marks.pending.is_none());
        let week = state.weeks.get_mut(&monday).unwrap();
        assert!(week.pending.is_none());
        week.held.take_releases(Err(Error::Unreadable), now);
    }
    assert!(host.reminder_week(&ctx, monday).is_none());
    assert!(Arc::ptr_eq(&events, &host.week(&ctx, monday).events));
}

#[test]
fn bls_host_fetches_once_on_background_worker_caches_and_throttles_manual_refresh() {
    use local_charts_calendar::bls::{BlsReport, parse_response};

    let host = CalendarHost::default();
    let ctx = egui::Context::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let sample = r#"{
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [{
                "seriesID": "CUSR0000SA0",
                "data": [
                    {"year": "2026", "period": "M11", "value": "337.2"},
                    {"year": "2026", "period": "M10", "value": "336.2"}
                ]
            }]
        }
    }"#;
    let t0 = 1_760_000_000_000_i64;
    let started = std::time::Instant::now();
    loop {
        let count = Arc::clone(&calls);
        let view = host.ask_bls_with(&ctx, t0, BlsReport::Cpi, false, false, move || {
            count.fetch_add(1, Ordering::SeqCst);
            parse_response(BlsReport::Cpi, sample)
        });
        if view.answered {
            assert!(view.data.is_some());
            assert!(view.error.is_none());
            assert!(!view.loading);
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "no BLS answer");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Subsequent frame within TTL reuses cache without launching another job.
    let count = Arc::clone(&calls);
    let cached = host.ask_bls_with(&ctx, t0 + 60_000, BlsReport::Cpi, false, false, move || {
        count.fetch_add(1, Ordering::SeqCst);
        parse_response(BlsReport::Cpi, sample)
    });
    assert!(cached.data.is_some());
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Manual refresh within 10s is throttled; past 10s triggers a single refresh.
    let count = Arc::clone(&calls);
    let _ = host.ask_bls_with(&ctx, t0 + 3_000, BlsReport::Cpi, false, true, move || {
        count.fetch_add(1, Ordering::SeqCst);
        parse_response(BlsReport::Cpi, sample)
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let started = std::time::Instant::now();
    loop {
        let count = Arc::clone(&calls);
        let view = host.ask_bls_with(&ctx, t0 + 15_000, BlsReport::Cpi, false, true, move || {
            count.fetch_add(1, Ordering::SeqCst);
            parse_response(BlsReport::Cpi, sample)
        });
        if calls.load(Ordering::SeqCst) == 2 && !view.loading {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "no refresh");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
