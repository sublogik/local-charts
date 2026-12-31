use super::*;
use crate::{Importance, Sector};

fn event(at_ms: i64, country: &str, name: &str, unit: Unit) -> EconomicEvent {
    EconomicEvent {
        at_ms,
        country: country.into(),
        name: name.into(),
        actual: None,
        forecast: None,
        prior: None,
        unit,
        digits: 2,
        exact_time: true,
        importance: Importance::High,
        sector: Some(Sector::Jobs),
    }
}

#[test]
fn dec_31_jobless_claims_matches_only_initial_claims_not_continuing_or_average() {
    let json = r#"[
        {
            "title": "Unemployment Claims",
            "country": "USD",
            "date": "2026-12-31T08:30:00-05:00",
            "impact": "High",
            "forecast": "188K",
            "previous": "195K"
        }
    ]"#;
    let entries = parse(json).expect("valid feed");
    assert_eq!(entries.len(), 1);
    let at_ms = parse_iso8601("2026-12-31T13:30:00Z").unwrap();
    assert_eq!(entries[0].at_ms, at_ms);
    assert_eq!(entries[0].country, "us");

    let k = Unit {
        percent: false,
        scale: Some('K'),
    };
    let mut events = vec![
        event(at_ms, "us", "Initial Jobless Claims", k),
        event(at_ms, "us", "Continuing Jobless Claims", k),
        event(at_ms, "us", "Initial Jobless Claims 4-Week Average", k),
    ];

    let updated = fill_missing(&mut events, &entries);
    assert_eq!(updated, 1);

    assert_eq!(events[0].forecast, Some(188.0));
    assert_eq!(events[0].prior, Some(195.0));
    assert_eq!(events[0].figure(events[0].forecast), "188K");
    assert_eq!(events[0].figure(events[0].prior), "195K");

    assert_eq!(events[1].forecast, None);
    assert_eq!(events[1].prior, None);
    assert_eq!(events[2].forecast, None);
    assert_eq!(events[2].prior, None);
}

#[test]
fn simultaneous_cpi_variants_never_cross_match() {
    let json = r#"[
        {"title":"CPI m/m","country":"USD","date":"2026-12-10T08:30:00-05:00","impact":"High","forecast":"0.3%","previous":"0.2%"},
        {"title":"CPI y/y","country":"USD","date":"2026-12-10T08:30:00-05:00","impact":"High","forecast":"2.7%","previous":"2.6%"},
        {"title":"Core CPI m/m","country":"USD","date":"2026-12-10T08:30:00-05:00","impact":"High","forecast":"0.2%","previous":"0.3%"},
        {"title":"Core CPI y/y","country":"USD","date":"2026-12-10T08:30:00-05:00","impact":"High","forecast":"3.3%","previous":"3.2%"}
    ]"#;
    let entries = parse(json).expect("valid");
    let at_ms = parse_iso8601("2026-12-10T13:30:00Z").unwrap();
    let pct = Unit {
        percent: true,
        scale: None,
    };
    let mut events = vec![
        event(at_ms, "us", "Inflation Rate MoM", pct),
        event(at_ms, "us", "Inflation Rate YoY", pct),
        event(at_ms, "us", "Core Inflation Rate MoM", pct),
        event(at_ms, "us", "Core Inflation Rate YoY", pct),
    ];

    assert_eq!(fill_missing(&mut events, &entries), 4);
    assert_eq!((events[0].forecast, events[0].prior), (Some(0.3), Some(0.2)));
    assert_eq!((events[1].forecast, events[1].prior), (Some(2.7), Some(2.6)));
    assert_eq!((events[2].forecast, events[2].prior), (Some(0.2), Some(0.3)));
    assert_eq!((events[3].forecast, events[3].prior), (Some(3.3), Some(3.2)));
}

#[test]
fn existing_biquote_values_are_never_overwritten() {
    let json = r#"[
        {"title":"Non-Farm Employment Change","country":"USD","date":"2026-12-04T08:30:00-05:00","impact":"High","forecast":"200K","previous":"180K"}
    ]"#;
    let entries = parse(json).expect("valid");
    let at_ms = parse_iso8601("2026-12-04T13:30:00Z").unwrap();
    let k = Unit {
        percent: false,
        scale: Some('K'),
    };
    let mut nfp = event(at_ms, "us", "Non Farm Payrolls", k);
    nfp.forecast = Some(215.0);
    nfp.prior = None;
    let mut events = vec![nfp];

    assert_eq!(fill_missing(&mut events, &entries), 1);
    assert_eq!(
        events[0].forecast,
        Some(215.0),
        "biquote forecast must be preserved"
    );
    assert_eq!(events[0].prior, Some(180.0), "missing prior is filled");
}

#[test]
fn unit_conversion_handles_scaling_and_rejects_incompatible_units() {
    let at_ms = parse_iso8601("2026-12-31T13:30:00Z").unwrap();
    let entry_k = Entry {
        at_ms,
        country: "us",
        title: "Unemployment Claims".into(),
        forecast: parse_figure("188K"),
        prior: parse_figure("1.64M"),
    };

    // 1. Same scale and cross-scale (M -> K).
    let mut target = event(
        at_ms,
        "us",
        "Initial Jobless Claims",
        Unit {
            percent: false,
            scale: Some('K'),
        },
    );
    assert_eq!(fill_missing(std::slice::from_mut(&mut target), &[entry_k.clone()]), 1);
    assert_eq!(target.forecast, Some(188.0));
    assert!((target.prior.unwrap() - 1640.0).abs() < 1e-6);

    // 2. Target with no unit and no figures adopts K cleanly.
    let mut bare = event(at_ms, "us", "Initial Jobless Claims", Unit::default());
    assert_eq!(fill_missing(std::slice::from_mut(&mut bare), &[entry_k.clone()]), 1);
    assert_eq!(bare.unit.scale, Some('K'));
    assert_eq!(bare.forecast, Some(188.0));

    // 3. Target with no unit metadata but actual=199 (already in thousands) must NOT get 188000!
    let mut already_thousands = event(at_ms, "us", "Initial Jobless Claims", Unit::default());
    already_thousands.actual = Some(199.0);
    assert_eq!(
        fill_missing(std::slice::from_mut(&mut already_thousands), &[entry_k.clone()]),
        0
    );
    assert_eq!(already_thousands.forecast, None);

    // 4. Target with no unit metadata and actual=199_000 (raw count) rescales 188K -> 188_000.
    let mut raw_count = event(at_ms, "us", "Initial Jobless Claims", Unit::default());
    raw_count.actual = Some(199_000.0);
    assert_eq!(fill_missing(std::slice::from_mut(&mut raw_count), &[entry_k]), 1);
    assert_eq!(raw_count.forecast, Some(188_000.0));

    // 5. Percent vs K is strictly rejected.
    let pct_entry = Entry {
        at_ms,
        country: "us",
        title: "Unemployment Claims".into(),
        forecast: parse_figure("2.5%"),
        prior: None,
    };
    let mut k_target = event(
        at_ms,
        "us",
        "Initial Jobless Claims",
        Unit {
            percent: false,
            scale: Some('K'),
        },
    );
    assert_eq!(fill_missing(std::slice::from_mut(&mut k_target), &[pct_entry]), 0);
    assert_eq!(k_target.forecast, None);

    // 6. Bare non-zero number against K target is rejected (ambiguous scale).
    let bare_entry = Entry {
        at_ms,
        country: "us",
        title: "Unemployment Claims".into(),
        forecast: parse_figure("188"),
        prior: None,
    };
    assert_eq!(fill_missing(std::slice::from_mut(&mut k_target), &[bare_entry]), 0);
    assert_eq!(k_target.forecast, None);
}

#[test]
fn currency_mapping_covers_major_economies_including_eu_and_ez() {
    let json = r#"[
        {"title":"CPI y/y","country":"EUR","date":"2026-12-18T10:00:00Z","impact":"High","forecast":"2.1%","previous":"2.0%"},
        {"title":"Trade Balance","country":"JPY","date":"2026-12-18T10:00:00Z","impact":"Medium","forecast":"-110B","previous":"-95B"},
        {"title":"Something","country":"All","date":"2026-12-18T10:00:00Z","impact":"Low","forecast":"1.0%","previous":""}
    ]"#;
    let entries = parse(json).expect("valid");
    assert_eq!(entries.len(), 2);

    let at_ms = parse_iso8601("2026-12-18T10:00:00Z").unwrap();
    let pct = Unit {
        percent: true,
        scale: None,
    };
    let b = Unit {
        percent: false,
        scale: Some('B'),
    };
    let mut events = vec![
        event(at_ms, "ez", "CPI YoY", pct),
        event(at_ms, "jp", "Trade Balance", b),
    ];
    assert_eq!(fill_missing(&mut events, &entries), 2);
    assert_eq!(events[0].forecast, Some(2.1));
    assert_eq!(events[1].forecast, Some(-110.0));
}

#[test]
fn figure_parser_handles_valid_and_rejects_ambiguous_strings() {
    assert_eq!(
        parse_figure("188K"),
        Some(Figure {
            value: 188.0,
            unit: Unit {
                percent: false,
                scale: Some('K')
            }
        })
    );
    assert_eq!(
        parse_figure("-0.2%"),
        Some(Figure {
            value: -0.2,
            unit: Unit {
                percent: true,
                scale: None
            }
        })
    );
    assert_eq!(
        parse_figure("1,234.5M"),
        Some(Figure {
            value: 1234.5,
            unit: Unit {
                percent: false,
                scale: Some('M')
            }
        })
    );
    assert_eq!(
        parse_figure("-110B"),
        Some(Figure {
            value: -110.0,
            unit: Unit {
                percent: false,
                scale: Some('B')
            }
        })
    );
    for bad in ["", " ", "-", "—", "N/A", "<0.1%", "0.50|0.40", "25bps", "abc"] {
        assert_eq!(parse_figure(bad), None, "{bad:?}");
    }
}

#[test]
fn malformed_feed_errors_and_ambiguous_duplicate_entries_are_skipped() {
    assert_eq!(parse("<html>not json</html>"), Err(Error::Unreadable));

    let dup_json = r#"[
        {"title":"CPI m/m","country":"USD","date":"2026-12-10T13:30:00Z","forecast":"0.3%","previous":"0.2%"},
        {"title":"CPI m/m","country":"USD","date":"2026-12-10T13:30:00Z","forecast":"0.4%","previous":"0.2%"}
    ]"#;
    let entries = parse(dup_json).expect("valid array");
    let at_ms = parse_iso8601("2026-12-10T13:30:00Z").unwrap();
    let mut events = vec![event(
        at_ms,
        "us",
        "CPI MoM",
        Unit {
            percent: true,
            scale: None,
        },
    )];
    assert_eq!(fill_missing(&mut events, &entries), 0);
    assert_eq!(events[0].forecast, None);
}

#[test]
fn u6_unemployment_gdp_subcomponents_rate_projections_and_biquote_duplicates_never_cross_match() {
    let at_ms = parse_iso8601("2026-12-04T13:30:00Z").unwrap();
    let pct = Unit {
        percent: true,
        scale: None,
    };

    // 1. NFP Friday: U-6 Unemployment Rate must NEVER inherit headline Unemployment Rate.
    let nfp_feed = parse(
        r#"[{"title":"Unemployment Rate","country":"USD","date":"2026-12-04T08:30:00-05:00","forecast":"4.1%","previous":"4.2%"}]"#,
    )
    .unwrap();
    let mut nfp_events = vec![
        event(at_ms, "us", "Unemployment Rate", pct),
        event(at_ms, "us", "U-6 Unemployment Rate", pct),
    ];
    assert_eq!(fill_missing(&mut nfp_events, &nfp_feed), 1);
    assert_eq!((nfp_events[0].forecast, nfp_events[0].prior), (Some(4.1), Some(4.2)));
    assert_eq!((nfp_events[1].forecast, nfp_events[1].prior), (None, None));

    // 2. GDP day: GDP Sales / Private Consumption / External Demand must NEVER inherit headline GDP.
    let gdp_feed = parse(
        r#"[{"title":"Final GDP q/q","country":"USD","date":"2026-12-04T08:30:00-05:00","forecast":"2.8%","previous":"3.0%"}]"#,
    )
    .unwrap();
    let mut gdp_events = vec![
        event(at_ms, "us", "GDP Growth Rate QoQ", pct),
        event(at_ms, "us", "GDP Sales QoQ", pct),
        event(at_ms, "us", "GDP Private Consumption QoQ", pct),
        event(at_ms, "us", "GDP External Demand QoQ", pct),
    ];
    assert_eq!(fill_missing(&mut gdp_events, &gdp_feed), 1);
    assert_eq!((gdp_events[0].forecast, gdp_events[0].prior), (Some(2.8), Some(3.0)));
    assert_eq!(gdp_events[1].forecast, None);
    assert_eq!(gdp_events[2].forecast, None);
    assert_eq!(gdp_events[3].forecast, None);

    // 3. Plural rate projections must never match PolicyRate.
    let rate_feed = parse(
        r#"[{"title":"Federal Funds Rate","country":"USD","date":"2026-12-04T08:30:00-05:00","forecast":"4.50%","previous":"4.75%"}]"#,
    )
    .unwrap();
    let mut rate_events = vec![
        event(at_ms, "us", "Fed Interest Rate Decision", pct),
        event(at_ms, "us", "Federal Funds Rate Projections", pct),
    ];
    assert_eq!(fill_missing(&mut rate_events, &rate_feed), 1);
    assert_eq!(rate_events[0].forecast, Some(4.5));
    assert_eq!(rate_events[1].forecast, None);

    // 4. Biquote-side duplicate collision: 2+ biquote events collapsing to the same key are both skipped.
    let mut collided = vec![
        event(at_ms, "us", "Advance GDP QoQ", pct),
        event(at_ms, "us", "Prelim GDP QoQ", pct),
    ];
    assert_eq!(fill_missing(&mut collided, &gdp_feed), 0);
    assert_eq!(collided[0].forecast, None);
    assert_eq!(collided[1].forecast, None);
}
