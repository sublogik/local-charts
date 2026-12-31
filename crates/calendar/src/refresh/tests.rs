use super::*;
use crate::Unit;

const NOW: i64 = 1_797_681_600_000;

fn release(at_ms: i64, forecast: Option<f64>, actual: Option<f64>) -> EconomicEvent {
    EconomicEvent {
        at_ms,
        country: "us".into(),
        name: "CPI".into(),
        actual,
        forecast,
        prior: None,
        unit: Unit::default(),
        digits: 1,
        exact_time: true,
        importance: Default::default(),
        sector: None,
    }
}

#[test]
fn a_release_that_is_due_is_asked_about_until_its_figure_is_in() {
    let out = [release(NOW - 60_000, Some(1.0), None)];
    assert_eq!(next_due(&out, NOW), NOW + AWAITING_MS);
    // In, or long past, or a speech with no figure to wait for.
    for events in [
        [release(NOW - 60_000, Some(1.0), Some(1.1))],
        [release(NOW - 2 * AWAITED_FOR_MS, Some(1.0), None)],
        [release(NOW - 60_000, None, None)],
    ] {
        assert_eq!(next_due(&events, NOW), NOW + FRESH_MS);
    }
    let soon = [release(NOW + 120_000, Some(1.0), None)];
    assert_eq!(next_due(&soon, NOW), NOW + 150_000);
    let tomorrow = [release(NOW + 86_400_000, Some(1.0), None)];
    assert_eq!(next_due(&tomorrow, NOW), NOW + FRESH_MS);
}

#[test]
fn a_failed_fetch_keeps_what_was_held() {
    let mut held: Held<Vec<EconomicEvent>> = Held::default();
    assert!(!held.answered);
    held.take_releases(Ok(vec![release(NOW, None, None)]), NOW);
    held.take_releases(Err(Error::Unreadable), NOW);
    assert!(held.answered);
    assert_eq!(held.known.len(), 1);
    assert_eq!(held.error, Some(Error::Unreadable));
    assert_eq!(held.due_ms, NOW + RETRY_MS);
}

fn rated_release(
    at_ms: i64,
    name: &str,
    importance: Importance,
    sector: Option<Sector>,
    actual: Option<f64>,
) -> EconomicEvent {
    EconomicEvent {
        at_ms,
        country: "us".into(),
        name: name.into(),
        actual,
        forecast: None,
        prior: None,
        unit: Unit::default(),
        digits: 0,
        exact_time: true,
        importance,
        sector,
    }
}

#[test]
fn rated_data_releases_without_forecast_or_prior_still_poll_every_minute() {
    // Dec 31 Initial Jobless Claims with blank forecast & prior before actual arrives.
    let claims = [rated_release(
        NOW - 60_000,
        "Initial Jobless Claims",
        Importance::High,
        Some(Sector::Jobs),
        None,
    )];
    assert_eq!(next_due(&claims, NOW), NOW + AWAITING_MS);

    // Scheduled 2 minutes ahead: wakes 30 seconds after release even with blank forecast/prior.
    let upcoming = [rated_release(
        NOW + 120_000,
        "Initial Jobless Claims",
        Importance::High,
        Some(Sector::Jobs),
        None,
    )];
    assert_eq!(next_due(&upcoming, NOW), NOW + 150_000);

    // Once actual arrives, returns to the standard 15-minute cadence.
    let printed = [rated_release(
        NOW - 60_000,
        "Initial Jobless Claims",
        Importance::High,
        Some(Sector::Jobs),
        Some(199.0),
    )];
    assert_eq!(next_due(&printed, NOW), NOW + FRESH_MS);
}

#[test]
fn speeches_minutes_press_conferences_and_holidays_are_not_polled_every_minute() {
    for (name, sector) in [
        ("FOMC Minutes", Some(Sector::Money)),
        ("Fed Chair Powell Speaks", Some(Sector::Money)),
        ("ECB President Lagarde Speech", Some(Sector::Money)),
        ("Fed Speeches", Some(Sector::Money)),
        ("FOMC Press Conference", Some(Sector::Money)),
        ("FOMC Statement", Some(Sector::Money)),
        ("Fed Beige Book", Some(Sector::Business)),
        ("OPEC Meetings", Some(Sector::Business)),
        ("G7 Meetings", Some(Sector::Government)),
        ("G20 Meetings", Some(Sector::Government)),
        ("Eurogroup Meetings", Some(Sector::Government)),
        ("US Bank Holiday", Some(Sector::Holidays)),
        ("New Year's Day", Some(Sector::Holidays)),
    ] {
        let events = [rated_release(
            NOW - 60_000,
            name,
            Importance::High,
            sector,
            None,
        )];
        assert_eq!(
            next_due(&events, NOW),
            NOW + FRESH_MS,
            "{name} should not trigger 1-minute polling"
        );
    }
}
