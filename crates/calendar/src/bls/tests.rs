use super::*;
use crate::{Importance, Sector, Unit};
use local_charts_market_core::calendar::parse_iso8601;

fn event(country: &str, name: &str) -> EconomicEvent {
    EconomicEvent {
        at_ms: 1_760_000_000_000,
        country: country.into(),
        name: name.into(),
        actual: None,
        forecast: None,
        prior: None,
        unit: Unit::default(),
        digits: 1,
        exact_time: true,
        importance: Importance::High,
        sector: Some(Sector::Prices),
    }
}

fn monthly_series_json(id: &str, entries: &[(i32, &str, &str)]) -> serde_json::Value {
    let data: Vec<serde_json::Value> = entries
        .iter()
        .map(|(year, period, value)| {
            serde_json::json!({
                "year": year.to_string(),
                "period": period,
                "periodName": "Month",
                "value": value,
            })
        })
        .collect();
    serde_json::json!({
        "seriesID": id,
        "data": data,
    })
}

#[test]
fn matches_only_us_bls_releases_and_rejects_foreign_or_non_bls_events() {
    // Supported US BLS releases
    assert_eq!(BlsReport::for_event(&event("us", "CPI y/y")), Some(BlsReport::Cpi));
    assert_eq!(BlsReport::for_event(&event("US", "Core CPI m/m")), Some(BlsReport::Cpi));
    assert_eq!(
        BlsReport::for_event(&event("us", "Consumer Price Index")),
        Some(BlsReport::Cpi)
    );
    assert_eq!(
        BlsReport::for_event(&event("us", "Nonfarm Payrolls")),
        Some(BlsReport::Employment)
    );
    assert_eq!(
        BlsReport::for_event(&event("us", "Unemployment Rate")),
        Some(BlsReport::Employment)
    );
    assert_eq!(
        BlsReport::for_event(&event("us", "Average Hourly Earnings m/m")),
        Some(BlsReport::Employment)
    );
    assert_eq!(
        BlsReport::for_event(&event("us", "Labor Force Participation Rate")),
        Some(BlsReport::Employment)
    );
    assert_eq!(
        BlsReport::for_event(&event("us", "Average Weekly Hours")),
        Some(BlsReport::Employment)
    );
    assert_eq!(BlsReport::for_event(&event("us", "PPI m/m")), Some(BlsReport::Ppi));
    assert_eq!(
        BlsReport::for_event(&event("us", "Core PPI y/y")),
        Some(BlsReport::Ppi)
    );
    assert_eq!(
        BlsReport::for_event(&event("us", "JOLTS Job Openings")),
        Some(BlsReport::Jolts)
    );
    assert_eq!(
        BlsReport::for_event(&event("us", "JOLTS Job Quits")),
        Some(BlsReport::Jolts)
    );

    // Non-US countries must NEVER match even with identical names
    assert_eq!(BlsReport::for_event(&event("eu", "CPI y/y")), None);
    assert_eq!(BlsReport::for_event(&event("gb", "Unemployment Rate")), None);
    assert_eq!(BlsReport::for_event(&event("ca", "PPI m/m")), None);
    assert_eq!(BlsReport::for_event(&event("jp", "Consumer Price Index")), None);

    // Non-BLS US releases (ADP, BEA PCE/GDP, DOL Jobless Claims, FOMC) must NOT match
    assert_eq!(
        BlsReport::for_event(&event("us", "ADP Employment Change")),
        None
    );
    assert_eq!(
        BlsReport::for_event(&event("us", "ADP Nonfarm Employment Change")),
        None
    );
    assert_eq!(
        BlsReport::for_event(&event("us", "Initial Jobless Claims")),
        None
    );
    assert_eq!(BlsReport::for_event(&event("us", "Core PCE m/m")), None);
    assert_eq!(BlsReport::for_event(&event("us", "GDP q/q")), None);
    assert_eq!(
        BlsReport::for_event(&event("us", "Fed Interest Rate Decision")),
        None
    );
}

#[test]
fn request_body_lists_all_curated_series_in_one_post_within_v1_limit() {
    for report in BlsReport::ALL {
        let specs = report.specs();
        assert!(specs.len() <= 25, "{report:?} exceeds BLS v1 25-series limit");
        let parsed: serde_json::Value =
            serde_json::from_str(&report.request_body(2026)).expect("valid JSON");
        assert_eq!(parsed["startyear"], "2024");
        assert_eq!(parsed["endyear"], "2026");
        let ids = parsed["seriesid"].as_array().unwrap();
        assert_eq!(ids.len(), specs.len());
    }
}

#[test]
fn parses_cpi_skips_m13_annual_average_and_computes_mom_yoy_and_sparkline() {
    // 14 months (Oct 2025..Nov 2026) plus an M13 annual average and a non-numeric placeholder.
    let mut entries: Vec<(i32, &str, &str)> = vec![
        (2026, "M13", "999.999"),
        (2026, "M11", "337.196"),
        (2026, "M10", "336.188"),
        (2026, "M09", "335.100"),
        (2026, "M08", "334.400"),
        (2026, "M07", "333.800"),
        (2026, "M06", "333.000"),
        (2026, "M05", "332.200"),
        (2026, "M04", "331.500"),
        (2026, "M03", "330.800"),
        (2026, "M02", "330.100"),
        (2026, "M01", "329.400"),
        (2025, "M12", "328.900"),
        (2025, "M11", "328.300"),
        (2025, "M10", "327.600"),
        (2025, "M09", "-"),
    ];
    // Reverse order input just like real BLS responses (newest first).
    let payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                monthly_series_json("CUSR0000SA0", &entries),
                monthly_series_json("CUSR0000SA0L1E", &[
                    (2026, "M11", "322.000"),
                    (2026, "M10", "321.000"),
                    (2025, "M11", "312.000"),
                ]),
            ]
        }
    })
    .to_string();
    entries.clear();

    let breakdown = parse_response(BlsReport::Cpi, &payload).expect("parses CPI");
    assert_eq!(breakdown.latest_period(None), Some((2026, 11)));
    let rows = breakdown.rows(None);
    assert_eq!(rows.len(), BlsReport::Cpi.specs().len());

    let headline = &rows[0];
    assert_eq!(headline.spec.category, BlsCategory::CpiAllItems);
    assert_eq!(
        headline.latest,
        Some(MonthPoint {
            year: 2026,
            month: 11,
            value: 337.196,
        })
    );
    // MoM: (337.196 - 336.188) / 336.188 * 100 = 0.29983...%
    assert!((headline.mom.unwrap() - 0.30).abs() < 0.01);
    // YoY: (337.196 - 328.300) / 328.300 * 100 = 2.7097...%
    assert!((headline.yoy.unwrap() - 2.71).abs() < 0.01);
    assert_eq!(headline.primary_text(), "+0.3%");
    assert_eq!(headline.yoy_text(), "+2.7%");
    // 14 valid monthly points -> 13 MoM diffs -> clamped to 12 sparkline points.
    assert_eq!(headline.sparkline.len(), 12);

    // Core CPI has 2026-11, 2026-10, 2025-11 -> exact YoY works even without intermediate months!
    let core = &rows[1];
    assert_eq!(core.spec.category, BlsCategory::CpiCore);
    assert!((core.mom.unwrap() - 0.3115).abs() < 0.01);
    assert!((core.yoy.unwrap() - 3.205).abs() < 0.01);
}

#[test]
fn parses_employment_ppi_and_jolts_units_and_deltas_accurately() {
    let emp_payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                monthly_series_json("CES0000000001", &[
                    (2026, "M11", "159288"),
                    (2026, "M10", "159061"),
                    (2025, "M11", "157148"),
                ]),
                monthly_series_json("LNS14000000", &[
                    (2026, "M11", "4.2"),
                    (2026, "M10", "4.1"),
                    (2025, "M11", "3.8"),
                ]),
                monthly_series_json("CES0500000003", &[
                    (2026, "M11", "35.61"),
                    (2026, "M10", "35.47"),
                    (2025, "M11", "34.24"),
                ]),
                monthly_series_json("CES0500000002", &[
                    (2026, "M11", "34.3"),
                    (2026, "M10", "34.2"),
                    (2025, "M11", "34.4"),
                ]),
            ]
        }
    })
    .to_string();

    let emp = parse_response(BlsReport::Employment, &emp_payload).unwrap();
    let rows = emp.rows(None);
    let nfp = rows
        .iter()
        .find(|r| r.spec.category == BlsCategory::EmpTotalNonfarm)
        .unwrap();
    assert_eq!(nfp.mom, Some(227.0));
    assert_eq!(nfp.yoy, Some(2140.0));
    assert_eq!(nfp.primary_text(), "+227K");
    assert_eq!(nfp.yoy_text(), "+2.14M");

    let u3 = rows
        .iter()
        .find(|r| r.spec.category == BlsCategory::EmpUnemploymentU3)
        .unwrap();
    assert_eq!(u3.primary_text(), "4.2%");
    assert_eq!(u3.mom_text(), "+0.1 pp");
    assert_eq!(u3.yoy_text(), "+0.4 pp");

    let ahe = rows
        .iter()
        .find(|r| r.spec.category == BlsCategory::EmpAverageHourlyEarnings)
        .unwrap();
    assert_eq!(ahe.latest_raw_text(), "$35.61");
    assert_eq!(ahe.primary_text(), "+0.4%");
    assert_eq!(ahe.yoy_text(), "+4.0%");

    let hours = rows
        .iter()
        .find(|r| r.spec.category == BlsCategory::EmpAverageWeeklyHours)
        .unwrap();
    assert_eq!(hours.primary_text(), "34.3h");
    assert_eq!(hours.mom_text(), "+0.1h");
    assert_eq!(hours.yoy_text(), "-0.1h");

    // PPI (including official Final Demand Trade Services WPSFD423)
    let ppi_payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                monthly_series_json("WPSFD4", &[
                    (2026, "M11", "146.2"),
                    (2026, "M10", "145.6"),
                    (2025, "M11", "142.0"),
                ]),
                monthly_series_json("WPSFD423", &[
                    (2026, "M11", "151.5"),
                    (2026, "M10", "150.0"),
                    (2025, "M11", "147.0"),
                ]),
            ]
        }
    })
    .to_string();
    let ppi = parse_response(BlsReport::Ppi, &ppi_payload).unwrap();
    let ppi_rows = ppi.rows(None);
    assert_eq!(ppi_rows[0].primary_text(), "+0.4%");
    assert_eq!(ppi_rows[0].yoy_text(), "+3.0%");
    let trade = ppi_rows
        .iter()
        .find(|r| r.spec.category == BlsCategory::PpiTradeServices)
        .unwrap();
    assert_eq!(trade.spec.series_id, "WPSFD423");
    assert_eq!(trade.primary_text(), "+1.0%");

    // JOLTS
    let jolts_payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                monthly_series_json("JTS000000000000000JOL", &[
                    (2026, "M10", "7744"),
                    (2026, "M09", "7372"),
                    (2025, "M10", "8844"),
                ]),
                monthly_series_json("JTS000000000000000QUR", &[
                    (2026, "M10", "2.1"),
                    (2026, "M09", "1.9"),
                    (2025, "M10", "2.3"),
                ]),
            ]
        }
    })
    .to_string();
    let jolts = parse_response(BlsReport::Jolts, &jolts_payload).unwrap();
    let jolts_rows = jolts.rows(None);
    assert_eq!(jolts_rows[0].primary_text(), "7.74M");
    assert_eq!(jolts_rows[0].mom_text(), "+372K");
    assert_eq!(jolts_rows[0].yoy_text(), "-1.10M");
    let quits = jolts_rows
        .iter()
        .find(|r| r.spec.category == BlsCategory::JoltsQuitsRate)
        .unwrap();
    assert_eq!(quits.primary_text(), "2.1%");
    assert_eq!(quits.yoy_text(), "-0.2 pp");
}

#[test]
fn replay_cutoff_hides_unreleased_months_using_report_publication_lag() {
    let cpi_payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                monthly_series_json("CUSR0000SA0", &[
                    (2026, "M11", "337.2"),
                    (2026, "M06", "333.0"),
                    (2026, "M05", "332.0"),
                    (2026, "M04", "331.0"),
                    (2025, "M05", "323.0"),
                    (2025, "M04", "322.0"),
                ]),
            ]
        }
    })
    .to_string();
    let cpi = parse_response(BlsReport::Cpi, &cpi_payload).unwrap();

    // CPI replay on June 10, 2026 (before May CPI mid-month drop): May & June are HIDDEN; April is latest.
    let june_10 = parse_iso8601("2026-06-10T12:00:00Z").unwrap();
    assert_eq!(cpi.latest_period(Some(june_10)), Some((2026, 4)));

    // CPI replay on June 18, 2026 (after May CPI release): May 2026 is visible, June & Nov hidden.
    let june_18 = parse_iso8601("2026-06-18T12:00:00Z").unwrap();
    assert_eq!(cpi.latest_period(Some(june_18)), Some((2026, 5)));
    let rows = cpi.rows(Some(june_18));
    assert_eq!(rows[0].latest.unwrap().month, 5);
    assert_eq!(rows[0].latest.unwrap().value, 332.0);
    assert!((rows[0].mom.unwrap() - ((332.0 - 331.0) / 331.0 * 100.0)).abs() < 1e-6);
    assert!((rows[0].yoy.unwrap() - ((332.0 - 323.0) / 323.0 * 100.0)).abs() < 1e-6);

    // Employment replay on June 4, 2026 (before first Friday): May NFP is HIDDEN; June 9 reveals it.
    let emp_payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                monthly_series_json("CES0000000001", &[
                    (2026, "M05", "159200"),
                    (2026, "M04", "159000"),
                ]),
            ]
        }
    })
    .to_string();
    let emp = parse_response(BlsReport::Employment, &emp_payload).unwrap();
    assert_eq!(
        emp.latest_period(Some(parse_iso8601("2026-06-04T12:00:00Z").unwrap())),
        Some((2026, 4))
    );
    assert_eq!(
        emp.latest_period(Some(parse_iso8601("2026-06-09T12:00:00Z").unwrap())),
        Some((2026, 5))
    );

    // JOLTS has a 2-month lag (released early M+2): on June 25, May JOLTS is STILL HIDDEN,
    // April JOLTS is visible, and July 12 reveals May JOLTS.
    let jolts_payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                monthly_series_json("JTS000000000000000JOL", &[
                    (2026, "M05", "7900"),
                    (2026, "M04", "7800"),
                    (2026, "M03", "7700"),
                ]),
            ]
        }
    })
    .to_string();
    let jolts = parse_response(BlsReport::Jolts, &jolts_payload).unwrap();
    assert_eq!(
        jolts.latest_period(Some(parse_iso8601("2026-06-25T12:00:00Z").unwrap())),
        Some((2026, 4))
    );
    assert_eq!(
        jolts.latest_period(Some(parse_iso8601("2026-07-12T12:00:00Z").unwrap())),
        Some((2026, 5))
    );

    // Replay before any fetched data: returns empty period and no values (never leaks 2026).
    let early = parse_iso8601("2025-01-10T00:00:00Z").unwrap();
    assert_eq!(cpi.latest_period(Some(early)), None);
    let early_rows = cpi.rows(Some(early));
    assert_eq!(early_rows[0].latest, None);
    assert_eq!(early_rows[0].primary_text(), "—");
    assert!(early_rows[0].sparkline.is_empty());
}

#[test]
fn rejects_out_of_range_years_without_arithmetic_overflow() {
    let payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                monthly_series_json("CUSR0000SA0", &[
                    (i32::MAX, "M12", "500.0"),
                    (i32::MIN, "M01", "100.0"),
                    (1850, "M06", "20.0"),
                    (2500, "M06", "900.0"),
                    (2026, "M11", "337.2"),
                    (2026, "M10", "336.2"),
                ]),
            ]
        }
    })
    .to_string();
    let breakdown = parse_response(BlsReport::Cpi, &payload).unwrap();
    assert_eq!(breakdown.series[0].points.len(), 2);
    assert_eq!(breakdown.latest_period(None), Some((2026, 11)));
    // Must not overflow when computing rows with or without replay cutoff.
    let rows = breakdown.rows(Some(parse_iso8601("2026-12-20T00:00:00Z").unwrap()));
    assert_eq!(rows[0].latest.unwrap().year, 2026);
}

#[test]
fn detects_bls_v1_daily_rate_limit_and_invalid_envelopes() {
    let not_processed = r#"{
        "status": "REQUEST_NOT_PROCESSED",
        "message": ["Request could not be serviced, as the daily threshold for total number of requests has been reached"]
    }"#;
    assert_eq!(
        parse_response(BlsReport::Cpi, not_processed),
        Err(BlsError::RateLimited)
    );

    let empty_with_limit = r#"{
        "status": "REQUEST_SUCCEEDED",
        "message": ["Daily limit exceeded for v1 requests"],
        "Results": {"series": []}
    }"#;
    assert_eq!(
        parse_response(BlsReport::Ppi, empty_with_limit),
        Err(BlsError::RateLimited)
    );

    let server_msg = r#"{
        "status": "REQUEST_FAILED",
        "message": ["Invalid Series ID"]
    }"#;
    assert_eq!(
        parse_response(BlsReport::Jolts, server_msg),
        Err(BlsError::Fetch("Invalid Series ID".into()))
    );

    assert_eq!(
        parse_response(BlsReport::Cpi, "not json"),
        Err(BlsError::Unreadable)
    );
}
