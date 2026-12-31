use super::*;
use crate::model::panel::benchmarks::{
    BenchmarkPrefs, DataPoint, Horizon, KeyStatus, RowState, SeriesHistory, SeriesRow,
};
use crate::ui::render_tests::{Clicker, Screen, gallery_dir};
use crate::ui::theme::{self, AppTheme};
use local_charts_market_core::calendar::days_from_civil;
use std::collections::BTreeMap;

/// Deterministic 12-year fixture histories across all 8 industries & all 9 commodity groups.
pub(crate) fn rich_fixture_histories() -> (BTreeMap<&'static str, SeriesHistory>, i64) {
    let end_day = days_from_civil(2026, 12, 30);
    // Keep fetched_at_ms fresh against real wall-clock `now_ms()` in offline workspace gallery tests.
    let now_ms = crate::clock::now_ms().max(end_day * 86_400_000);
    let mut map = BTreeMap::new();

    for (idx, series) in CATALOG.iter().enumerate() {
        // Leave Tier B MemoryIndex / FRED / EIA unconfigured by default to showcase fail-closed
        // `Key optional` gating cleanly in UI & screenshots.
        if series.source.optional_provider().is_some() {
            continue;
        }
        let base = match series.id {
            "comm_wti" => 52.0,
            "comm_brent" => 56.0,
            "spread_wti_brent" => -4.0,
            "comm_rbob" => 1.65,
            "comm_heating_oil" => 1.80,
            "spread_crack_321" => 18.5,
            "comm_natgas" => 2.65,
            "comm_ttf" => 28.0,
            "comm_jkm" => 10.5,
            "comm_uranium_sruuf" => 14.0,
            "comm_gold" => 1280.0,
            "comm_silver" => 17.5,
            "comm_platinum" => 960.0,
            "comm_palladium" => 880.0,
            "spread_gold_silver" => 74.0,
            "comm_copper" => 2.75,
            "comm_aluminum" => 1920.0,
            "comm_hrc_steel" => 640.0,
            "comm_iron_ore" => 82.0,
            "comm_corn" => 390.0,
            "comm_wheat" => 510.0,
            "comm_kc_wheat" => 535.0,
            "comm_soybeans" => 1020.0,
            "comm_soy_oil" => 34.0,
            "comm_soy_meal" => 320.0,
            "comm_oats" => 285.0,
            "comm_rough_rice" => 12.8,
            "spread_soy_crush" => 1.15,
            "comm_coffee" => 145.0,
            "comm_sugar" => 15.2,
            "comm_cocoa" => 2850.0,
            "comm_cotton" => 71.0,
            "comm_orange_juice" => 165.0,
            "comm_live_cattle" => 122.0,
            "comm_feeder_cattle" => 154.0,
            "comm_lean_hogs" => 72.0,
            "usda_boxed_beef" => 235.0,
            "usda_pork_cutout" => 86.0,
            "comm_milk" => 16.5,
            "comm_butter" => 210.0,
            "comm_cheese" => 1.72,
            "comm_nfdm" => 118.0,
            "comm_dry_whey" => 44.0,
            "comm_lumber" => 495.0,
            "gpu_h100_spot" => 2.65,
            "gpu_h200_spot" => 3.55,
            "gpu_b200_spot" => 4.90,
            "yahoo_sox" => 720.0,
            "ust_10y" => 2.35,
            "ust_2y" => 1.45,
            "ust_2s10s" => 90.0,
            "yahoo_vix" => 15.5,
            "yahoo_move" => 68.0,
            "yahoo_dxy" => 95.0,
            "spread_copper_gold" => 2.15,
            "defillama_stables" => 45_000_000_000.0,
            "defillama_tvl" => 38_000_000_000.0,
            "bls_electricity" => 0.145,
            "alt_crypto_fng" => 52.0,
            _ => 100.0 + (idx as f64) * 3.5,
        };

        // Vary depth authentically: GPU spot = 60 days, Lumber = 4.3 years, most = 11+ years.
        let total_days: i64 = match series.id {
            "gpu_h100_spot" | "gpu_h200_spot" | "gpu_b200_spot" => 60,
            "comm_lumber" => 365 * 4 + 120,
            "defillama_stables" | "defillama_tvl" | "alt_crypto_fng" => 365 * 8 + 30,
            _ => 365 * 11 + 40,
        };
        let step_days: i64 = match series.cadence {
            crate::model::panel::benchmarks::Cadence::Monthly => 30,
            crate::model::panel::benchmarks::Cadence::Weekly => 7,
            _ => 7, // dense weekly samples over 11Y + daily trailing 45d for speed & crispness
        };

        let start_day = end_day - total_days;
        let phase = (idx as f64) * 0.73;
        let drift = if idx % 3 == 0 {
            0.52
        } else if idx % 3 == 1 {
            -0.14
        } else {
            0.28
        };

        let mut pts = Vec::new();
        let mut d = start_day;
        while d <= end_day {
            let t = (d - start_day) as f64 / total_days.max(1) as f64;
            let wave = (t * 14.0 + phase).sin() * 0.11 + (t * 39.0 + phase * 1.7).cos() * 0.045;
            let mult = (1.0 + drift * t + wave).max(0.25);
            let value = if base < 0.0 {
                base * (1.0 + wave)
            } else {
                base * mult
            };
            pts.push(DataPoint { day: d, value });
            if d > end_day - 45
                && !matches!(
                    series.cadence,
                    crate::model::panel::benchmarks::Cadence::Monthly
                )
            {
                d += 1;
            } else {
                d += step_days;
            }
        }
        map.insert(series.id, SeriesHistory::from_unsorted(pts, now_ms));
    }

    (map, now_ms)
}

pub(crate) fn rich_fixture_snapshot() -> BenchmarksSnapshot {
    let (histories, _now_ms) = rich_fixture_histories();
    let mut rows = Vec::with_capacity(CATALOG.len());
    for series in CATALOG {
        if let Some(provider) = series.source.optional_provider() {
            rows.push(SeriesRow::empty(series, RowState::KeyRequired(provider)));
        } else if let Some(hist) = histories.get(series.id) {
            rows.push(SeriesRow::from_history(series, hist, RowState::Ready, false));
        } else {
            rows.push(SeriesRow::empty(series, RowState::Idle));
        }
    }
    BenchmarksSnapshot {
        rows,
        histories,
        prefs: BenchmarkPrefs::default(),
        keys: KeyStatus::default(),
        loading_count: 0,
    }
}

#[test]
fn three_mode_switcher_row_click_overlay_hide_and_key_drawer_all_work() {
    use std::cell::RefCell;
    let snapshot = RefCell::new(rich_fixture_snapshot());
    let view = RefCell::new(BenchmarksView::default());
    let mut clicker = Clicker::new(vec2(1180.0, 720.0));

    let mut run_frame = |ui: &mut Ui| {
        let evs = view.borrow_mut().show(ui, &snapshot.borrow(), false);
        for ev in evs {
            match ev {
                BenchmarksEvent::HideSeries(id) => {
                    snapshot.borrow_mut().prefs.hide_series(id);
                }
                BenchmarksEvent::RestoreAllHidden => {
                    snapshot.borrow_mut().prefs.restore_all();
                }
                _ => {}
            }
        }
    };

    for _ in 0..3 {
        clicker.frame(vec![], &mut run_frame);
    }

    // Switch to Table mode via segmented control.
    clicker.click_text("Table", &mut run_frame);
    assert_eq!(view.borrow().mode, ViewMode::Table);

    // Switch to Graph mode and back to Split.
    clicker.click_text("Graph", &mut run_frame);
    assert_eq!(view.borrow().mode, ViewMode::Graph);
    clicker.click_text("Split", &mut run_frame);
    assert_eq!(view.borrow().mode, ViewMode::Split);

    // Switch to Commodities tab.
    clicker.click_text("Commodities", &mut run_frame);
    assert_eq!(view.borrow().section, SectionTab::Commodities);

    // Open Optional API keys drawer.
    clicker.click("API keys", &mut run_frame);
    assert!(view.borrow().show_keys_drawer);
    clicker.click("API keys", &mut run_frame);
    assert!(!view.borrow().show_keys_drawer);

    // Toggle normalized overlay comparison on Gold alongside WTI.
    view.borrow_mut().selected_id = "comm_wti";
    view.borrow_mut().toggle_overlay("comm_gold");
    assert_eq!(view.borrow().overlays, vec!["comm_gold"]);
    for _ in 0..2 {
        clicker.frame(vec![], &mut run_frame);
    }
}

#[test]
fn pseudo_locale_renders_cleanly_without_panics_across_modes() {
    let snapshot = rich_fixture_snapshot();
    crate::i18n::with_locale(crate::i18n::Locale::PSEUDO, || {
        for mode in ViewMode::ALL {
            let mut view = BenchmarksView {
                mode,
                ..BenchmarksView::default()
            };
            let mut screen = Screen::new(vec2(1180.0, 720.0));
            for _ in 0..3 {
                let _ = screen.run(Vec::new(), |ui| {
                    view.show(ui, &snapshot, false);
                });
            }
        }
    });
}

/// Offscreen PNG gallery for visual inspection (Dark & Light):
/// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib ui::panel::benchmarks::tests::gallery_benchmarks -- --ignored`
#[test]
#[ignore = "writes images for a person to look at"]
fn gallery_benchmarks() {
    if gallery_dir().is_none() {
        return;
    }
    let _guard = theme::RestoreDefaultTheme;
    let snapshot = rich_fixture_snapshot();

    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        // 1. Benchmarks Split view (side-by-side Table + interactive Graph)
        {
            let mut view = BenchmarksView {
                section: SectionTab::Benchmarks,
                mode: ViewMode::Split,
                industry: Some(Industry::Energy),
                selected_id: "comm_wti",
                graph_horizon: Horizon::Y5,
                ..BenchmarksView::default()
            };
            let mut screen = Screen::new(vec2(1240.0, 740.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    view.show(ui, &snapshot, false);
                }));
            }
            screen.save(&format!("benchmarks-split-{theme_name}"), last.unwrap());
        }

        // 2. Benchmarks Table view with all 10 evolution horizons (`7D..10Y | All`) + Semiconductors Key Optional
        {
            let mut view = BenchmarksView {
                section: SectionTab::Benchmarks,
                mode: ViewMode::Table,
                industry: None,
                selected_id: "yahoo_sox",
                ..BenchmarksView::default()
            };
            let mut screen = Screen::new(vec2(1280.0, 740.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    view.show(ui, &snapshot, false);
                }));
            }
            screen.save(&format!("benchmarks-table-evolution-{theme_name}"), last.unwrap());
        }

        // 3. Benchmarks Graph 10Y view with multi-series normalized % overlay comparison
        {
            let mut view = BenchmarksView {
                section: SectionTab::Benchmarks,
                mode: ViewMode::Graph,
                selected_id: "comm_gold",
                graph_horizon: Horizon::Y10,
                overlays: vec!["comm_copper", "comm_wti"],
                ..BenchmarksView::default()
            };
            let mut screen = Screen::new(vec2(1160.0, 700.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    view.show(ui, &snapshot, false);
                }));
            }
            screen.save(&format!("benchmarks-graph-10y-{theme_name}"), last.unwrap());
        }

        // 4. Narrow sidebar / single grid cell responsive stacked view (380px wide)
        {
            let mut view = BenchmarksView {
                section: SectionTab::Benchmarks,
                mode: ViewMode::Split,
                industry: Some(Industry::Semiconductors),
                selected_id: "bls_semi_ppi",
                graph_horizon: Horizon::Y5,
                ..BenchmarksView::default()
            };
            let mut screen = Screen::new(vec2(380.0, 740.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    view.show(ui, &snapshot, false);
                }));
            }
            screen.save(&format!("benchmarks-narrow-sidebar-{theme_name}"), last.unwrap());
        }
    }
}
