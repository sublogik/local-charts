use super::*;
use std::cell::RefCell;

/// 2026-12-19 12:00 UTC.
const NOW: i64 = 1_797_681_600_000;

fn row(id: &str, time: &str) -> String {
    format!(
        r#"{{"id":"{id}","time":"{time}","countryCode":"US","name":"Retail Sales m/m",
        "importance":"high","unit":"percent","multiplier":"none","digits":1,"actual":0,
        "forecast":0.3,"previous":0.2,"revisedPrevious":0.3,"timeMode":"exact"}}"#
    )
}

#[test]
fn lane_d_calendar_rejects_malformed_offsets_without_shifting_events() {
    let utc = instant("2026-01-01T08:00:00Z").unwrap();
    for offset in ["+02:00", "+0200"] {
        assert_eq!(instant(&format!("2026-01-01T10:00:00{offset}")), Some(utc));
    }
    for bad in ["+0:2:00", "+02::00", "+020:0", "+0200:"] {
        assert_eq!(instant(&format!("2026-01-01T10:00:00{bad}")), None, "{bad}");
    }
}

#[test]
fn lane_d2_clock_and_date_component_widths_do_not_shift_events() {
    assert!(instant("2026-01-01T00:00:00Z").is_some());
    let accepted: Vec<_> = [
        "2026-1-001T00:00:00Z",
        "2026-01-01T1:000:00Z",
        "2026-01-01T+1:00:00Z",
    ]
    .into_iter()
    .filter(|text| instant(text).is_some())
    .collect();
    assert!(
        accepted.is_empty(),
        "malformed timestamps accepted: {accepted:?}"
    );
}

#[test]
fn a_release_is_read_with_its_revised_prior() {
    let asked = RefCell::new(Vec::new());
    let answer = format!(
        "[{},{{\"junk\":true}},{}]",
        row("a", "2026-12-16T13:30:00Z"),
        row("a", "2026-12-16T13:30:00Z"),
    );
    let events = fetch(NOW, &|url| {
        asked.borrow_mut().push(url.to_owned());
        Ok(answer.clone())
    })
    .expect("events");
    // One release, however many stretches answered it, and a row of nothing left out.
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(event.at_ms, 1_797_427_800_000);
    assert_eq!(event.country, "us");
    assert_eq!(event.prior, Some(0.3));
    assert_eq!(event.figure(event.actual), "0%");
    assert!(event.exact_time);
    // The whole window, a stretch at a time, each starting where the last ended.
    let asked = asked.into_inner();
    assert!(asked[0].contains("importance=high&limit=500&from=2026-09-18&to=2026-10-18"));
    assert!(asked[1].contains("from=2026-10-18"));
    assert!(asked.last().expect("asked").ends_with("to=2027-03-21"));
}

#[test]
fn a_full_page_is_asked_again_in_halves() {
    let full = format!(
        "[{}]",
        vec![row("x", "2026-12-16T13:30:00Z"); PAGE].join(",")
    );
    let asked = RefCell::new(0usize);
    let events = fetch(NOW, &|_| {
        let mut asked = asked.borrow_mut();
        *asked += 1;
        // Only the first request answers a full page.
        Ok(if *asked == 1 {
            full.clone()
        } else {
            "[]".to_owned()
        })
    })
    .expect("events");
    assert!(
        events.is_empty(),
        "a full page is thrown away, not half kept"
    );
    // Seven stretches, one of them asked once more as two.
    assert_eq!(asked.into_inner(), 9);
}

#[test]
fn an_answer_that_is_no_list_is_an_error() {
    let answer = fetch(NOW, &|_| Ok("<html>".to_owned()));
    assert_eq!(answer, Err(Error::Unreadable));
}

#[test]
fn a_week_is_asked_for_whatever_the_rating_with_its_categories() {
    let asked = RefCell::new(Vec::new());
    let answer = r#"[{"id":"h","time":"2026-12-25T00:00:00Z","countryCode":"US","name":"Christmas",
        "importance":"none","sector":"holidays","timeMode":"date"},
        {"id":"p","time":"2026-12-23T13:30:00Z","countryCode":"US","name":"Core PCE",
        "importance":"medium","sector":"prices"}]"#;
    // Monday 2026-12-21.
    let events = days(20_807, 20_815, Rated::Any, &|url| {
        asked.borrow_mut().push(url.to_owned());
        Ok(answer.to_owned())
    })
    .expect("events");
    assert_eq!(
        asked.into_inner(),
        [format!("{URL}?limit={PAGE}&from=2026-12-20&to=2026-12-28")]
    );
    let read: Vec<_> = events
        .iter()
        .map(|event| (event.importance, event.sector, event.exact_time))
        .collect();
    assert_eq!(
        read,
        [
            (Importance::Medium, Some(Sector::Prices), true),
            (Importance::None, Some(Sector::Holidays), false),
        ]
    );
}

#[test]
fn economies_are_listed_by_name_with_their_codes_lowered() {
    let read =
        countries_of(r#"[{"code":"US","name":"United States"},{"code":"AU","name":"Australia"}]"#)
            .expect("countries");
    let codes: Vec<&str> = read.iter().map(|country| country.code.as_str()).collect();
    assert_eq!(codes, ["au", "us"]);
}

#[test]
fn a_week_is_asked_for_with_the_whole_day_either_side_of_it() {
    let asked = std::cell::RefCell::new(Vec::new());
    // Monday 2026-12-21: Sunday evening west of UTC is already the next Monday there.
    fetch_week(20_808, &|url| {
        asked.borrow_mut().push(url.to_owned());
        Ok("[]".to_owned())
    })
    .expect("week");
    assert_eq!(
        asked.into_inner(),
        [format!("{URL}?limit={PAGE}&from=2026-12-20&to=2026-12-29")]
    );
}

/// One row with `fields` besides its id, time, economy and name.
fn read_row(fields: &str) -> EconomicEvent {
    let answer = format!(
        r#"[{{"id":"a","time":"2026-12-18T02:53:00Z","countryCode":"JP","name":"Rate",
        "importance":"high"{fields}}}]"#
    );
    let asked = RefCell::new(false);
    fetch(NOW, &|_| {
        Ok(if asked.replace(true) {
            "[]".to_owned()
        } else {
            answer.clone()
        })
    })
    .expect("events")
    .remove(0)
}

#[test]
fn only_a_release_of_a_date_alone_has_no_time_of_day() {
    for (fields, exact) in [
        (r#","timeMode":"exact""#, true),
        (r#","timeMode":"tentative""#, true),
        (r#","timeMode":"date""#, false),
        ("", true),
    ] {
        assert_eq!(read_row(fields).exact_time, exact, "{fields}");
    }
}

#[test]
fn a_figure_takes_its_unit_and_magnitude_from_the_row() {
    for (multiplier, scale) in [
        ("thousands", Some('K')),
        ("millions", Some('M')),
        ("billions", Some('B')),
        ("trillions", Some('T')),
        ("none", None),
    ] {
        let event = read_row(&format!(r#","multiplier":"{multiplier}""#));
        assert_eq!(event.unit.scale, scale, "{multiplier}");
    }
    let event = read_row(r#","unit":"percent","previous":0.2"#);
    assert!(event.unit.percent);
    // Two decimals where the row does not say, and the first prior where none was revised.
    assert_eq!(event.digits, 2);
    assert_eq!(event.prior, Some(0.2));
}

#[test]
fn a_stretch_that_cannot_be_had_fails_the_whole_fetch() {
    let asked = RefCell::new(0);
    let answer = fetch(NOW, &|_| {
        *asked.borrow_mut() += 1;
        if *asked.borrow() < 3 {
            Ok("[]".to_owned())
        } else {
            Err(Error::Fetch("offline".into()))
        }
    });
    assert_eq!(answer, Err(Error::Fetch("offline".into())));
    assert_eq!(*asked.borrow(), 3);
}

#[test]
fn halving_stops_at_two_days_and_keeps_what_the_page_holds() {
    let full = format!(
        "[{}]",
        vec![row("x", "2026-12-16T13:30:00Z"); PAGE].join(",")
    );
    let events = fetch(NOW, &|_| Ok(full.clone())).expect("an end to it");
    assert_eq!(events.len(), 1);
}

#[test]
fn a_range_keeps_both_its_days_whole_and_nothing_past_them() {
    let asked = std::cell::RefCell::new(Vec::new());
    // 2026-12-21 to 2026-12-22.
    let events = fetch_range(20_808, 20_809, false, &|url| {
        asked.borrow_mut().push(url.to_owned());
        Ok(format!(
            "[{},{},{}]",
            row("a", "2026-12-20T23:59:00Z"),
            row("b", "2026-12-22T23:59:00Z"),
            row("c", "2026-12-23T00:00:00Z"),
        ))
    })
    .expect("range");
    assert_eq!(events.len(), 1);
    assert_eq!(
        asked.into_inner(),
        [format!("{URL}?limit={PAGE}&from=2026-12-21&to=2026-12-23")]
    );
}

#[test]
fn malformed_or_out_of_range_timestamps_are_rejected() {
    for bad in [
        "2026-01-01Tinf:00:00Z",
        "2026-01-01TNaN:00:00Z",
        "292277025-01-01T00:00:00Z",
        "2026-02-30T00:00:00Z",
    ] {
        assert_eq!(instant(bad), None, "{bad:?}");
    }
}
