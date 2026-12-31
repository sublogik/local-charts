use super::*;
use local_charts_market_core::calendar::days_from_civil;
use std::collections::BTreeMap;

#[test]
fn catalog_covers_all_eight_industries_and_all_commodities_without_dead_symbols() {
    for industry in Industry::ALL {
        let count = CATALOG.iter().filter(|s| s.industry == industry).count();
        assert!(count >= 3, "industry {industry:?} should have >= 3 series");
        assert!(!catalog::categories_for(industry).is_empty());
    }

    // Dead Yahoo symbols identified by live verification MUST NEVER appear.
    let forbidden = ["LBS=F", "^BDI", "UX=F", "LTH=F", "COB=F", "PRK=F"];
    for s in CATALOG {
        if let SourceSpec::Yahoo { symbol } = s.source {
            assert!(
                !forbidden.contains(&symbol),
                "dead Yahoo symbol {symbol} leaked into catalog"
            );
        }
        if let Some(chart_sym) = s.chart_symbol {
            for dead in forbidden {
                assert!(
                    !chart_sym.contains(dead),
                    "dead symbol {dead} in chart_symbol for {}",
                    s.id
                );
            }
        }
    }

    // ^MOVE label override must be clean.
    let move_idx = series_by_id("yahoo_move").expect("MOVE index present");
    assert_eq!(move_idx.name, "ICE BofA MOVE Index");
    // Lumber must use LBR=F.
    let lumber = series_by_id("comm_lumber").expect("Lumber present");
    assert_eq!(lumber.source, SourceSpec::Yahoo { symbol: "LBR=F" });

    // Dedicated Commodities universe covers all 9 groups and >= 35 contracts + spreads.
    for group in CommodityGroup::ALL {
        let n = catalog::commodity_series()
            .filter(|s| s.commodity_group == Some(group))
            .count();
        assert!(n >= 1, "commodity group {group:?} should be non-empty");
    }
    assert!(catalog::commodity_series().count() >= 40);

    // Every series ID must be unique.
    let mut ids = std::collections::HashSet::new();
    for s in CATALOG {
        assert!(ids.insert(s.id), "duplicate series id {}", s.id);
    }
}

#[test]
fn evolution_computes_all_ten_horizons_and_respects_cadence_and_depth() {
    // 11 years of daily linear series: value = 100 + 0.1 * day_offset.
    let start_day = days_from_civil(2015, 1, 1);
    let end_day = days_from_civil(2026, 12, 31);
    let mut pts = Vec::new();
    let mut d = start_day;
    while d <= end_day {
        // Simulate weekdays only (skip Sat/Sun).
        if (d + 4).rem_euclid(7) < 5 {
            pts.push(DataPoint {
                day: d,
                value: 100.0 + (d - start_day) as f64 * 0.05,
            });
        }
        d += 1;
    }
    let history = SeriesHistory::from_unsorted(pts, 1_000);
    let evo = math::compute_evolution(&history, Cadence::Daily);
    for h in Horizon::ALL {
        let v = evo.get(h).unwrap_or_else(|| panic!("horizon {h:?} missing"));
        assert!(v.is_finite() && v > 0.0, "horizon {h:?} = {v}");
    }
    // Longer horizons must strictly exceed shorter horizons on a monotonically rising series.
    assert!(evo.get(Horizon::Y10).unwrap() > evo.get(Horizon::Y7).unwrap());
    assert!(evo.get(Horizon::Y7).unwrap() > evo.get(Horizon::Y5).unwrap());
    assert!(evo.get(Horizon::Y5).unwrap() > evo.get(Horizon::Y3).unwrap());
    assert!(evo.get(Horizon::Y3).unwrap() > evo.get(Horizon::Y1).unwrap());
    assert!(evo.get(Horizon::Y1).unwrap() > evo.get(Horizon::M6).unwrap());
    assert!(evo.get(Horizon::M6).unwrap() > evo.get(Horizon::M3).unwrap());
    assert!(evo.get(Horizon::M3).unwrap() > evo.get(Horizon::M1).unwrap());
    assert!(evo.get(Horizon::M1).unwrap() > evo.get(Horizon::D7).unwrap());

    // Monthly cadence: 7D must be None, 1M..10Y populated.
    let mut m_pts = Vec::new();
    for year in 2015..=2026 {
        for month in 1..=12 {
            m_pts.push(DataPoint {
                day: days_from_civil(year, month, 1),
                value: 50.0 + ((year - 2015) * 12 + (month as i64 - 1)) as f64,
            });
        }
    }
    let m_hist = SeriesHistory::from_unsorted(m_pts, 1_000);
    let m_evo = math::compute_evolution(&m_hist, Cadence::Monthly);
    assert_eq!(m_evo.get(Horizon::D7), None);
    for h in Horizon::GRAPH {
        assert!(m_evo.get(h).is_some(), "monthly horizon {h:?} should exist");
    }

    // Short 2-year history: 7D..1Y + All present, 3Y..10Y must be None.
    let short_start = days_from_civil(2025, 1, 1);
    let short_pts: Vec<DataPoint> = (short_start..=days_from_civil(2026, 12, 31))
        .map(|day| DataPoint {
            day,
            value: 100.0 + (day - short_start) as f64 * 0.1,
        })
        .collect();
    let short_hist = SeriesHistory::from_unsorted(short_pts, 1_000);
    let short_evo = math::compute_evolution(&short_hist, Cadence::Daily);
    assert!(short_evo.get(Horizon::D7).is_some());
    assert!(short_evo.get(Horizon::Y1).is_some());
    assert!(short_evo.get(Horizon::All).is_some());
    assert_eq!(short_evo.get(Horizon::Y3), None);
    assert_eq!(short_evo.get(Horizon::Y5), None);
    assert_eq!(short_evo.get(Horizon::Y7), None);
    assert_eq!(short_evo.get(Horizon::Y10), None);
}

#[test]
fn zero_base_and_non_finite_inputs_never_produce_nan_or_inf() {
    let d0 = days_from_civil(2026, 1, 1);
    let hist = SeriesHistory::from_unsorted(
        [
            DataPoint { day: d0, value: 0.0 },
            DataPoint {
                day: d0 + 10,
                value: f64::NAN,
            },
            DataPoint {
                day: d0 + 15,
                value: f64::INFINITY,
            },
            DataPoint {
                day: d0 + 30,
                value: 12.5,
            },
        ],
        0,
    );
    assert_eq!(hist.points.len(), 2);
    let evo = math::compute_evolution(&hist, Cadence::Daily);
    for h in Horizon::ALL {
        assert_eq!(evo.get(h), None, "zero base must yield None, never Inf/NaN");
    }
    assert_eq!(math::format_pct(Some(f64::NAN)), "—");
    assert_eq!(math::format_pct(Some(f64::INFINITY)), "—");
    assert_eq!(math::format_pct(Some(-0.02)), "0.0%");
    assert_eq!(math::format_pct(Some(0.02)), "0.0%");
    assert_eq!(math::format_pct(Some(-0.0)), "0.0%");

    // Negative currency formatting puts minus sign before `$` and normalizes -0.00.
    let spread = series_by_id("spread_wti_brent").unwrap();
    assert_eq!(spread.format_value(-3.83), "-$3.83");
    assert_eq!(spread.format_value(-0.001), "$0.00");
    assert_eq!(spread.format_value(f64::NAN), "—");

    // Short histories must NOT falsely populate longer horizons:
    // 2-day daily history must yield None for 7D; 2-month (60d) monthly history must yield None for 3M.
    let two_day = SeriesHistory::from_unsorted(
        [
            DataPoint { day: d0, value: 10.0 },
            DataPoint { day: d0 + 2, value: 11.0 },
        ],
        0,
    );
    assert_eq!(
        math::compute_evolution(&two_day, Cadence::Daily).get(Horizon::D7),
        None
    );

    let two_month = SeriesHistory::from_unsorted(
        [
            DataPoint { day: days_from_civil(2026, 10, 1), value: 100.0 },
            DataPoint { day: days_from_civil(2026, 11, 1), value: 102.0 },
            DataPoint { day: days_from_civil(2026, 12, 1), value: 105.0 },
        ],
        0,
    );
    let m_evo = math::compute_evolution(&two_month, Cadence::Monthly);
    assert!(m_evo.get(Horizon::M1).is_some());
    assert_eq!(m_evo.get(Horizon::M3), None);
}

#[test]
fn formula_spreads_and_normalized_overlays_match_exact_math() {
    let d0 = days_from_civil(2026, 1, 1);
    let d1 = days_from_civil(2026, 1, 2);
    let mut legs = BTreeMap::new();
    legs.insert(
        "RB=F",
        SeriesHistory::from_unsorted(
            [
                DataPoint { day: d0, value: 2.0 },
                DataPoint { day: d1, value: 2.2 },
            ],
            0,
        ),
    );
    legs.insert(
        "HO=F",
        SeriesHistory::from_unsorted(
            [
                DataPoint { day: d0, value: 2.5 },
                DataPoint { day: d1, value: 2.6 },
            ],
            0,
        ),
    );
    legs.insert(
        "CL=F",
        SeriesHistory::from_unsorted(
            [
                DataPoint { day: d0, value: 70.0 },
                DataPoint { day: d1, value: 72.0 },
            ],
            0,
        ),
    );
    let crack = math::evaluate_formula(FormulaKind::Crack321, &legs, 123).unwrap();
    // Day 0: (2*2.0*42 + 2.5*42 - 3*70) / 3 = (168 + 105 - 210) / 3 = 21.0
    assert!((crack.points[0].value - 21.0).abs() < 1e-9);
    // Day 1: (2*2.2*42 + 2.6*42 - 3*72) / 3 = (184.8 + 109.2 - 216) / 3 = 26.0
    assert!((crack.points[1].value - 26.0).abs() < 1e-9);

    let norm = math::normalize_to_pct("crack", "3-2-1", &crack, Horizon::All).unwrap();
    assert!((norm.points[0].value - 0.0).abs() < 1e-9);
    assert!((norm.latest_pct.unwrap() - ((26.0 - 21.0) / 21.0 * 100.0)).abs() < 1e-6);
}

#[test]
fn prefs_hide_show_item_category_and_industry_and_roundtrip_json() {
    let mut prefs = BenchmarkPrefs::default();
    let wti = series_by_id("comm_wti").unwrap();
    let brent = series_by_id("comm_brent").unwrap();
    let gold = series_by_id("comm_gold").unwrap();

    assert!(!prefs.is_series_hidden(wti));
    assert_eq!(prefs.hidden_series_count(CATALOG), 0);

    // Hide individual series.
    assert!(prefs.hide_series(wti.id));
    assert!(prefs.is_series_hidden(wti));
    assert!(!prefs.is_series_hidden(brent));
    assert_eq!(prefs.hidden_series_count(CATALOG), 1);

    // Hide category.
    assert!(prefs.hide_category(Industry::Energy, "Crude Oil"));
    assert!(prefs.is_series_hidden(brent));
    assert!(!prefs.is_series_hidden(gold));

    // Hide whole industry.
    assert!(prefs.hide_industry(Industry::Metals));
    assert!(prefs.is_series_hidden(gold));

    // JSON round-trip.
    let json = serde_json::to_string(&prefs).unwrap();
    let restored: BenchmarkPrefs = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, prefs);

    // Restore all.
    assert!(prefs.restore_all());
    assert_eq!(prefs.hidden_series_count(CATALOG), 0);
}
