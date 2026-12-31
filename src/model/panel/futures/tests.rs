use super::*;
use jiff::civil::Date;
use local_charts_market_core::market::futures::CloseBasis;
use std::collections::HashMap;

// 2026-12-31T15:00:00Z
const DEC_31_2026_MS: i64 = 1_798_729_200_000;

#[test]
fn catalog_covers_major_futures_roots_and_resolves_symbols() {
    for code in [
        "ES", "NQ", "YM", "RTY", "CL", "BZ", "NG", "GC", "SI", "HG", "ZC", "ZS", "ZW", "LE",
        "HE", "6E", "ZB", "ZN",
    ] {
        let spec = root_by_code(code).unwrap_or_else(|| panic!("missing root {code}"));
        assert!(spec.tick_size > 0.0 && spec.point_value > 0.0);
        assert!(spec.tick_value() > 0.0);
        assert!(!spec.delivery_months.is_empty());
    }

    assert_eq!(resolve_root_from_symbol("ES=F").unwrap().root, "ES");
    assert_eq!(resolve_root_from_symbol("/ES").unwrap().root, "ES");
    assert_eq!(resolve_root_from_symbol("ES1!").unwrap().root, "ES");
    assert_eq!(resolve_root_from_symbol("ESH27.CME").unwrap().root, "ES");
    assert_eq!(resolve_root_from_symbol("MESH27.CME").unwrap().root, "MES");
    assert_eq!(resolve_root_from_symbol("CLG27.NYM").unwrap().root, "CL");
    assert_eq!(resolve_root_from_symbol("6E=F").unwrap().root, "6E");
    assert_eq!(resolve_root_from_symbol("AAPL"), None);
    assert_eq!(resolve_root_from_symbol("BTCUSDT"), None);
}

#[test]
fn contango_backwardation_flat_and_annualized_roll_yield_math() {
    // Contango: M1 = 6000, M2 = 6060, 91 days apart.
    // Spread = +60 (+1.0%), long roll yield = ((6000-6060)/6000)*(365/91)*100 = -4.010989%
    let contango = compute_calendar_spread("M1", "M2", 6000.0, 6060.0, 91).unwrap();
    assert!((contango.spread_abs - 60.0).abs() < 1e-9);
    assert!((contango.spread_pct.unwrap() - 1.0).abs() < 1e-9);
    let expected_ann = ((6000.0 - 6060.0) / 6000.0) * (365.0 / 91.0) * 100.0;
    assert!((contango.annualized_roll_yield_pct.unwrap() - expected_ann).abs() < 1e-6);
    assert_eq!(
        classify_term_structure(Some(6000.0), Some(6060.0), contango.annualized_roll_yield_pct),
        TermStructureState::Contango
    );

    // Backwardation: CL M1 = 72.50, M2 = 71.20, 30 days apart.
    let back = compute_calendar_spread("M1", "M2", 72.50, 71.20, 30).unwrap();
    assert!((back.spread_abs - (-1.30)).abs() < 1e-9);
    assert!(back.annualized_roll_yield_pct.unwrap() > 0.0);
    assert_eq!(
        classify_term_structure(Some(72.50), Some(71.20), back.annualized_roll_yield_pct),
        TermStructureState::Backwardation
    );

    // Flat: near == far or microscopic difference.
    let flat = compute_calendar_spread("M1", "M2", 100.0, 100.01, 90).unwrap();
    assert_eq!(
        classify_term_structure(Some(100.0), Some(100.01), flat.annualized_roll_yield_pct),
        TermStructureState::Flat
    );
}

#[test]
fn zero_negative_price_and_non_positive_dte_edge_cases_are_safe() {
    // Negative front oil price (April 2020 style) must NOT produce bogus percentage or NaN.
    assert_eq!(annualized_roll_yield(-37.63, 20.43, 30), None);
    assert_eq!(annualized_roll_yield(0.0, 20.0, 30), None);
    assert_eq!(annualized_roll_yield(70.0, 71.0, 0), None);
    assert_eq!(annualized_roll_yield(70.0, 71.0, -5), None);
    assert_eq!(annualized_roll_yield(f64::NAN, 71.0, 30), None);
    assert_eq!(annualized_roll_yield(70.0, f64::INFINITY, 30), None);

    let neg_spread = compute_calendar_spread("M1", "M2", -37.63, 20.43, 30).unwrap();
    assert!((neg_spread.spread_abs - 58.06).abs() < 1e-6);
    assert_eq!(neg_spread.spread_pct, None);
    assert_eq!(neg_spread.annualized_roll_yield_pct, None);
    assert_eq!(
        classify_term_structure(Some(-37.63), Some(20.43), None),
        TermStructureState::Contango
    );
}

#[test]
fn builds_full_curve_snapshot_sorts_and_flags_roll_soon() {
    let es = root_by_code("ES").unwrap();
    let expiries = generate_expiries(es, Date::constant(2026, 12, 31), DEFAULT_TENOR_COUNT);
    assert_eq!(expiries.len(), DEFAULT_TENOR_COUNT);
    assert_eq!(expiries[0].local_symbol, "ESH27");
    assert_eq!(expiries[1].local_symbol, "ESM27");

    let mut quotes = HashMap::new();
    let prices = [6042.50, 6088.75, 6132.00, 6176.25, 6218.50, 6260.00];
    for (i, c) in expiries.iter().enumerate() {
        quotes.insert(
            c.yahoo_symbol.clone(),
            ContractQuoteInput {
                price: Some(prices[i]),
                change_pct: Some(0.42 - (i as f64) * 0.03),
                volume: Some(1_200_000.0 / ((i + 1) as f64).powi(2)),
                basis: Some(CloseBasis::LastTrade),
            },
        );
    }

    let snap = FuturesCurveSnapshot::build(es, DEC_31_2026_MS, &quotes, CloseBasis::LastTrade);
    assert_eq!(snap.contracts.len(), 6);
    assert_eq!(snap.quoted_count, 6);
    assert_eq!(snap.state, TermStructureState::Contango);
    assert!(snap.front_spread.is_some());
    assert!((snap.front_spread.as_ref().unwrap().spread_abs - 46.25).abs() < 1e-9);
    assert!(snap.contracts[0].is_front);
    assert_eq!(snap.contracts[0].spread_vs_front, Some(0.0));
    assert!((snap.contracts[1].spread_vs_front.unwrap() - 46.25).abs() < 1e-9);

    // Sorting by price descending reverses the contango curve.
    let desc = snap.sorted_indices(FuturesSortColumn::Price, SortDir::Desc);
    assert_eq!(desc[0], 5);
    assert_eq!(desc[5], 0);
}

#[test]
fn expiry_calendar_handles_year_end_leap_year_and_past_expiry_roll() {
    // 1. Year-end boundary (2026-12-31): ES M1 is Mar 2027 (never an expired Dec 2026 contract).
    let es = root_by_code("ES").unwrap();
    let dec31 = Date::constant(2026, 12, 31);
    let es_curve = generate_expiries(es, dec31, 4);
    assert_eq!(es_curve.len(), 4);
    assert_eq!(es_curve[0].local_symbol, "ESH27");
    assert!(es_curve.iter().all(|c| c.expiry >= dec31));

    // 2. Leap day (2028-02-29): monthly energy (CL) and metals (GC) produce strictly ordered,
    // unexpired dates with valid February leap-year calendar handling.
    let leap_day = Date::constant(2028, 2, 29);
    for code in ["ES", "CL", "GC", "NG"] {
        let spec = root_by_code(code).unwrap();
        let curve = generate_expiries(spec, leap_day, 6);
        assert_eq!(curve.len(), 6, "{code} must generate 6 tenors on leap day");
        assert!(
            curve.iter().all(|c| c.expiry >= leap_day),
            "{code} yielded expired contract on leap day"
        );
        for pair in curve.windows(2) {
            assert!(
                pair[0].expiry < pair[1].expiry,
                "{code} expiries must be strictly increasing"
            );
        }
    }

    // 3. Past-expiry roll boundary: on the exact expiry day of ESH27 (2027-03-19) ESH27 is still
    // active (DTE = 0); on the next day (2027-03-20), M1 rolls cleanly to ESM27!
    let exp_day = es_curve[0].expiry;
    assert_eq!(exp_day, Date::constant(2027, 3, 19));
    let on_expiry = generate_expiries(es, exp_day, 2);
    assert_eq!(on_expiry[0].local_symbol, "ESH27");
    let day_after = exp_day.tomorrow().unwrap();
    let after_expiry = generate_expiries(es, day_after, 2);
    assert_eq!(after_expiry[0].local_symbol, "ESM27");
    assert!(after_expiry[0].expiry > day_after);
}
