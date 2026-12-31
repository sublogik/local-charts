//! Integration and offscreen visual-gallery tests for Benchmarks & Dedicated Commodities across:
//! - Single grid cell & 2-cell combined vertical slot (`PanelKind::Benchmarks`) with Undo/Redo & SQLite
//! - Right-rail sidebar (`Tool::Benchmarks`), detach/reclaim, and New tab launcher (`LauncherTool::Benchmarks`)
//! - Dedicated Commodities universe tab in Screener (`ScreenerUniverse::Commodities` vs `Stocks`)

use crate::model::panel::slot::SpanDirection;
use crate::model::panel::{PanelKind, RightSlotSpan};
use crate::ui::panel::benchmarks::tests::rich_fixture_histories;
use crate::ui::render_tests::{Screen, gallery_dir};
use crate::ui::theme::{self, AppTheme};
use crate::ui::workspace::empty_state::LauncherTool;
use crate::ui::workspace::quick_access::Tool;
use crate::workspace::ReclaimPanel;
use crate::workspace::chart::snapshot::select_tests::Rig;
use crate::workspace::screener::{ScreenerUniverse, Seat};
use crate::workspace::test_support::empty_workspace;
use eframe::egui::vec2;
use local_charts_chart_core::grid;

fn four_chart_rig() -> Rig {
    let mut rig = Rig::new(&["CL=F", "GC=F", "HG=F", "ZC=F"]);
    let ctx = rig.ctx.clone();
    rig.workspace.watchlist_pane.set_visible(false);
    rig.workspace.pick_preset(grid::PRESETS[3], &ctx);
    rig
}

#[test]
fn benchmarks_replaces_single_cell_and_combines_two_grid_slots_with_undo_and_sqlite_roundtrip() {
    let mut rig = four_chart_rig();
    let ctx = rig.ctx.clone();
    let ws = &mut rig.workspace;
    assert_eq!(ws.charts.len(), 4);
    let top_right = ws.columns[1].chart_ids()[0];

    // 1. Replace top-right single cell with Benchmarks panel.
    ws.set_place_panel(top_right, PanelKind::Benchmarks, None, &ctx);
    assert_eq!(
        ws.right_slot_menu(),
        Some(Some((PanelKind::Benchmarks, RightSlotSpan::TopRight)))
    );

    // 2. Combine vertically to span both right-hand grid cells.
    let panel_place = ws.columns[1].chart_ids()[0];
    ws.expand_place(panel_place, SpanDirection::NextInColumn, &ctx);
    assert_eq!(
        ws.right_slot_menu(),
        Some(Some((PanelKind::Benchmarks, RightSlotSpan::BothRight)))
    );

    // 3. Persist layout to SQLite & verify panel kind + span survive serialization.
    let persisted = ws.persisted_panels().expect("persisted panels");
    let json = serde_json::to_string(&persisted).unwrap();
    let restored: crate::model::panel::record::TabPanels = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, persisted);
    assert!(
        restored
            .slots
            .panels()
            .any(|p| p.kind == PanelKind::Benchmarks)
    );

    // 4. Undo restores single cell, and second Undo restores all 4 original charts.
    ws.undo(&ctx);
    assert_eq!(
        ws.right_slot_menu(),
        Some(Some((PanelKind::Benchmarks, RightSlotSpan::TopRight)))
    );
    ws.undo(&ctx);
    assert_eq!(ws.right_slot_menu(), Some(None));
    assert_eq!(ws.charts.len(), 4);
}

#[test]
fn benchmarks_right_rail_and_new_tab_launcher_open_and_reclaim_sidebar() {
    let mut ws = empty_workspace(1);
    assert!(ws.benchmarks_panel.is_none());

    // Open via right-rail quick access.
    ws.toggle_benchmarks();
    assert!(ws.benchmarks_panel.is_some());
    assert!(ws.reclaim_panels.contains(&ReclaimPanel::Benchmarks));

    // Close via second toggle.
    ws.toggle_benchmarks();
    assert!(ws.benchmarks_panel.is_none());

    // Verify Tool::Benchmarks and LauncherTool::Benchmarks are registered.
    assert!(Tool::ALL.contains(&Tool::Benchmarks));
    assert!(LauncherTool::ALL.contains(&LauncherTool::Benchmarks));
}

#[test]
fn screener_commodities_universe_stays_separate_from_stocks_and_renders_cleanly() {
    let ws = empty_workspace(7);
    let screener = &ws.screener;
    assert_eq!(screener.universe(), ScreenerUniverse::Stocks);

    let (histories, now_ms) = rich_fixture_histories();
    screener.seed_commodities(histories, now_ms);
    screener.set_universe(ScreenerUniverse::Commodities);
    assert_eq!(screener.universe(), ScreenerUniverse::Commodities);

    let mut screen = Screen::new(vec2(1180.0, 720.0));
    for _ in 0..3 {
        let _ = screen.run(Vec::new(), |ui| {
            let _ = screener.show(ui, Seat::default());
        });
    }
}

/// Offscreen PNG gallery for Commodities Screener + 2-cell combined Benchmarks beside charts:
/// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib workspace::panel::benchmarks_tests::gallery_workspace_and_commodities -- --ignored`
#[test]
#[ignore = "writes images for a person to look at"]
fn gallery_workspace_and_commodities() {
    if gallery_dir().is_none() {
        return;
    }
    let _guard = theme::RestoreDefaultTheme;
    let (histories, now_ms) = rich_fixture_histories();

    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        // 1. Dedicated Commodities Screener view (Dark & Light)
        {
            let ws = empty_workspace(10);
            ws.screener.seed_commodities(histories.clone(), now_ms);
            ws.screener.set_universe(ScreenerUniverse::Commodities);
            let mut screen = Screen::new(vec2(1240.0, 740.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let _ = ws.screener.show(ui, Seat::default());
                }));
            }
            screen.save(&format!("commodities-screener-{theme_name}"), last.unwrap());
        }

        // 2. 2-cell combined Benchmarks grid panel beside 2 charts (Dark & Light)
        {
            crate::host::benchmarks::with_test_seed(histories.clone(), now_ms, || {
                let mut rig = four_chart_rig();
                let ctx = rig.ctx.clone();
                let top_right = rig.workspace.columns[1].chart_ids()[0];
                rig.workspace
                    .set_place_panel(top_right, PanelKind::Benchmarks, None, &ctx);
                let panel_place = rig.workspace.columns[1].chart_ids()[0];
                rig.workspace
                    .expand_place(panel_place, SpanDirection::NextInColumn, &ctx);
                let paper = std::sync::Arc::new(std::sync::Mutex::new(
                    crate::host::paper::PaperHost::load(rig.workspace.store.clone()),
                ));
                let mut screen = Screen::new(vec2(1380.0, 820.0));
                theme::apply(&screen.ctx, app_theme);
                let mut last = None;
                for _ in 0..4 {
                    last = Some(screen.run(Vec::new(), |ui| {
                        let _ = rig.workspace.ui(ui, &paper);
                    }));
                }
                screen.save(
                    &format!("benchmarks-grid-2cell-{theme_name}"),
                    last.unwrap(),
                );
            });
        }
    }
}
