use super::*;

#[test]
#[ignore = "asks biquote.io over the network"]
fn the_calendar_answers_with_releases() {
    let events = fetch(crate::clock::now_ms()).expect("the calendar answers");
    assert!(events.len() > 100, "{} releases", events.len());
    assert!(events.is_sorted_by_key(|event| event.at_ms));
    assert!(events.iter().any(|event| event.country == "us"));
    assert!(events.iter().any(|event| event.actual.is_some()));
    assert!(
        events
            .iter()
            .any(|event| event.at_ms > crate::clock::now_ms())
    );
}

#[test]
#[ignore = "asks biquote.io over the network"]
fn a_week_and_the_economies_are_answered() {
    let today = crate::clock::now_ms().div_euclid(86_400_000);
    let monday = local_charts_calendar::week::monday_of(today);
    let week = fetch_week(monday).expect("a week");
    assert!(week.len() > 50, "{} releases", week.len());
    assert!(week.iter().any(|event| event.sector.is_some()));
    let countries = fetch_countries().expect("economies");
    assert!(countries.iter().any(|country| country.code == "us"));
}

#[test]
fn a_range_nobody_waits_for_asks_the_provider_for_nothing() {
    let given_up = fetch_range(20_000, 20_060, true, &|| true);
    assert!(matches!(given_up, Err(Error::Fetch(_))), "{given_up:?}");
}

#[test]
fn fallback_caches_within_ttl_backs_off_on_errors_and_skips_unrelated_weeks() {
    use local_charts_calendar::{Importance, Sector, Unit};
    use local_charts_market_core::calendar::parse_iso8601;
    use std::cell::Cell;

    let now_ms = parse_iso8601("2026-12-31T13:20:00Z").unwrap();
    let at_ms = parse_iso8601("2026-12-31T13:30:00Z").unwrap();
    let old_ms = parse_iso8601("2026-10-15T13:30:00Z").unwrap();
    let make_claims = |ts: i64, forecast: Option<f64>, prior: Option<f64>| EconomicEvent {
        at_ms: ts,
        country: "us".into(),
        name: "Initial Jobless Claims".into(),
        actual: None,
        forecast,
        prior,
        unit: Unit {
            percent: false,
            scale: Some('K'),
        },
        digits: 0,
        exact_time: true,
        importance: Importance::High,
        sector: Some(Sector::Jobs),
    };
    let feed = r#"[{"title":"Unemployment Claims","country":"USD","date":"2026-12-31T08:30:00-05:00","forecast":"188K","previous":"195K"}]"#;

    let mut cache = FallbackCache::default();
    let calls = Cell::new(0usize);
    let t0 = Instant::now();

    // 1. Events with complete forecast+prior or in old weeks trigger ZERO fallback requests.
    let mut complete = [make_claims(at_ms, Some(190.0), Some(195.0))];
    cache.enrich(&mut complete, now_ms, t0, &|_| {
        calls.set(calls.get() + 1);
        Ok(feed.to_owned())
    });
    let mut old = [make_claims(old_ms, None, None)];
    cache.enrich(&mut old, now_ms, t0, &|_| {
        calls.set(calls.get() + 1);
        Ok(feed.to_owned())
    });
    assert_eq!(calls.get(), 0);

    // 2. Missing forecast/prior in current week fetches once and caches across 1-min refreshes.
    let mut missing = [make_claims(at_ms, None, None)];
    cache.enrich(&mut missing, now_ms, t0, &|_| {
        calls.set(calls.get() + 1);
        Ok(feed.to_owned())
    });
    assert_eq!(calls.get(), 1);
    assert_eq!((missing[0].forecast, missing[0].prior), (Some(188.0), Some(195.0)));

    let mut minute_later = [make_claims(at_ms, None, None)];
    cache.enrich(&mut minute_later, now_ms + 60_000, t0 + Duration::from_secs(60), &|_| {
        calls.set(calls.get() + 1);
        Ok(feed.to_owned())
    });
    assert_eq!(calls.get(), 1, "1-minute poll must reuse cached fallback");
    assert_eq!(minute_later[0].forecast, Some(188.0));

    // 3. Soft-fail + backoff on network/429 error leaves biquote events untouched.
    let mut failing = FallbackCache::default();
    let err_calls = Cell::new(0usize);
    let mut untouched = [make_claims(at_ms, None, None)];
    failing.enrich(&mut untouched, now_ms, t0, &|_| {
        err_calls.set(err_calls.get() + 1);
        Err(Error::Fetch("HTTP 429".into()))
    });
    assert_eq!(err_calls.get(), 1);
    assert_eq!((untouched[0].forecast, untouched[0].prior), (None, None));
    // Within backoff window (1 minute later), no retry is attempted.
    failing.enrich(&mut untouched, now_ms + 60_000, t0 + Duration::from_secs(60), &|_| {
        err_calls.set(err_calls.get() + 1);
        Ok(feed.to_owned())
    });
    assert_eq!(err_calls.get(), 1, "backoff must suppress immediate retries");
}

#[test]
fn bls_cache_enforces_normal_ttl_post_release_ttl_and_rate_limit_backoff() {
    use local_charts_calendar::bls::{BlsError, BlsReport, parse_response};
    use local_charts_calendar::{Importance, Sector, Unit};
    use local_charts_market_core::calendar::parse_iso8601;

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
    let breakdown = parse_response(BlsReport::Cpi, sample).unwrap();
    let t0 = parse_iso8601("2026-12-10T13:35:00Z").unwrap();

    let mut entry = bls::CacheEntry::default();
    assert!(entry.is_due(t0, false));
    entry.record(Ok(breakdown.clone()), t0);

    // Within 60m normal TTL -> not due; within 5m post-release -> not due.
    assert!(!entry.is_due(t0 + 4 * 60_000, true));
    assert!(!entry.is_due(t0 + 30 * 60_000, false));
    // Past 5m during post-release window -> due; still cached outside post-release window.
    assert!(entry.is_due(t0 + 5 * 60_000, true));
    assert!(!entry.is_due(t0 + 5 * 60_000, false));
    // Past 60m normal TTL -> due.
    assert!(entry.is_due(t0 + 60 * 60_000, false));

    // Manual refresh throttling (10s gap).
    assert!(!entry.can_manual_refresh(t0 + 5_000));
    assert!(entry.can_manual_refresh(t0 + 10_000));

    // Rate limit backoff keeps cached data and suppresses retries for 30m, then 60m.
    entry.record(Err(BlsError::RateLimited), t0 + 60 * 60_000);
    assert!(entry.data.is_some(), "cached breakdown stays visible on error");
    assert_eq!(entry.error, Some(BlsError::RateLimited));
    assert!(!entry.is_due(t0 + 89 * 60_000, true));
    assert!(entry.is_due(t0 + 90 * 60_000, true));

    // Post-release window detection strictly checks matching US BLS events within 45m.
    let cpi_event = EconomicEvent {
        at_ms: parse_iso8601("2026-12-10T13:30:00Z").unwrap(),
        country: "us".into(),
        name: "CPI y/y".into(),
        actual: Some(2.7),
        forecast: Some(2.6),
        prior: Some(2.6),
        unit: Unit {
            percent: true,
            scale: None,
        },
        digits: 1,
        exact_time: true,
        importance: Importance::High,
        sector: Some(Sector::Prices),
    };
    assert!(bls::in_post_release_window(&[cpi_event.clone()], BlsReport::Cpi, t0));
    assert!(!bls::in_post_release_window(&[cpi_event.clone()], BlsReport::Ppi, t0));
    assert!(!bls::in_post_release_window(
        &[cpi_event],
        BlsReport::Cpi,
        t0 + 50 * 60_000
    ));
}
