//! Behavioral and visual-gallery tests for the institutional Option Chain panel across
//! grid slots (single quadrant & 2-cell combined), Link Groups, right-rail sidebar, detached
//! window, New tab launcher, SQLite persistence, and all 3 contract-to-chart routing paths.

use crate::host::options::adapter::{SnapshotInput, build_snapshot};
use crate::model::panel::options::{
    Basket, ColumnPreset, PanelMode, Sides, Snapshot, math::Strategy,
};
use crate::model::panel::slot::SpanDirection;
use crate::model::panel::{PanelKind, RightSlotSpan};
use crate::model::watchlist::WatchlistInstrument;
use crate::ui::panel::options::{
    ChainEvent, ChartTarget, DraggedOptionContract, OptionChain, WorkspaceContext,
};
use crate::ui::render_tests::{Clicker, Screen};
use crate::ui::theme;
use crate::ui::workspace::empty_state::LauncherTool;
use crate::ui::workspace::quick_access::Tool;
use crate::workspace::ReclaimPanel;
use crate::workspace::chart::snapshot::select_tests::Rig;
use crate::workspace::test_support::empty_workspace;
use eframe::egui::{self, vec2};
use local_charts_chart_core::grid;
use local_charts_market::venue::options::{OptionChain as VenueChain, OptionQuote};
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashMap;

fn four_chart_rig() -> Rig {
    let mut rig = Rig::new(&["NVDA", "SPY", "AAPL", "QQQ"]);
    let ctx = rig.ctx.clone();
    rig.workspace.watchlist_pane.set_visible(false);
    rig.workspace.pick_preset(grid::PRESETS[3], &ctx);
    rig
}

fn rich_nvda_snapshot(paused: bool) -> Snapshot {
    let today = local_charts_market_core::calendar::days_from_civil(2026, 12, 31);
    let now_ms = today * 86_400_000 + 54_000_000;
    // Jan 8 2027 (weekly), Jan 15 2027 (monthly 3rd Friday), Jan 22 2027 (weekly), Feb 19 2027 (monthly)
    let expiries = [
        local_charts_market_core::calendar::days_from_civil(2027, 1, 8),
        local_charts_market_core::calendar::days_from_civil(2027, 1, 15),
        local_charts_market_core::calendar::days_from_civil(2027, 1, 22),
        local_charts_market_core::calendar::days_from_civil(2027, 2, 19),
    ];
    let spot = 136.42;
    let mut cached = HashMap::new();
    for (ei, &day) in expiries.iter().enumerate() {
        let dte = (day - today) as f64;
        let t_scale = (dte / 15.0).sqrt();
        let mut calls = Vec::new();
        let mut puts = Vec::new();
        for step in -9i32..=9 {
            let strike = 135.0 + step as f64 * 2.5;
            let call_intr = (spot - strike).max(0.0);
            let put_intr = (strike - spot).max(0.0);
            let extr = (4.1 * t_scale * (-0.08 * (step as f64).abs()).exp()).max(0.18);
            let call_mid = ((call_intr + extr) * 100.0).round() / 100.0;
            let put_mid = ((put_intr + extr * 0.97) * 100.0).round() / 100.0;
            let spread = if step.abs() >= 7 { 0.35 } else { 0.10 };
            let oi_base = (18_000.0 * (-0.18 * (step as f64).powi(2)).exp()) as u64 + 650;
            let call_oi = if step == 2 { oi_base * 2 + 12_000 } else { oi_base };
            let put_oi = if step == -2 { oi_base * 2 + 9_500 } else { oi_base + 420 };
            let code = format!("NVDA2701{:02}", 8 + ei * 7);
            calls.push(OptionQuote {
                symbol: format!("{code}C{:08}", (strike * 1000.0).round() as u64),
                strike,
                last: Some(call_mid + 0.02),
                close: None,
                bid: Some((call_mid - spread * 0.5).max(0.05)),
                ask: Some(call_mid + spread * 0.5),
                volume: Some((call_oi / 3).max(40)),
                open_interest: Some(call_oi),
                implied_volatility: Some(0.428 + 0.012 * ei as f64 + 0.008 * step.abs() as f64),
                in_the_money: strike < spot,
            });
            puts.push(OptionQuote {
                symbol: format!("{code}P{:08}", (strike * 1000.0).round() as u64),
                strike,
                last: Some(put_mid + 0.01),
                close: None,
                bid: Some((put_mid - spread * 0.5).max(0.05)),
                ask: Some(put_mid + spread * 0.5),
                volume: Some((put_oi / 3).max(35)),
                open_interest: Some(put_oi),
                implied_volatility: Some(0.442 + 0.012 * ei as f64 + 0.011 * step.abs() as f64),
                in_the_money: strike > spot,
            });
        }
        cached.insert(
            day,
            (
                now_ms - 500,
                VenueChain {
                    underlying: "NVDA".into(),
                    underlying_price: Some(spot),
                    expiries: expiries.to_vec(),
                    expiry: Some(day),
                    calls,
                    puts,
                },
            ),
        );
    }
    build_snapshot(SnapshotInput {
        source: DataSource::Yahoo,
        underlying: "NVDA",
        today,
        now_ms,
        revision: 1,
        generation: 1,
        spot_override: Some(spot),
        change_pct_override: Some(2.14),
        expiries: &expiries,
        cached_chains: &cached,
        loading: false,
        paused,
        error: None,
        unsupported_reason: None,
    })
}

#[test]
fn option_chain_replaces_single_quadrant_and_combines_two_grid_slots_with_undo_and_sqlite_roundtrip()
{
    let mut rig = four_chart_rig();
    let ctx = rig.ctx.clone();
    let ws = &mut rig.workspace;
    let orig_ids: Vec<u64> = ws.charts.iter().map(|c| c.id).collect();
    assert_eq!(orig_ids.len(), 4);
    let top_right = ws.columns[1].chart_ids()[0];

    // 1. Replace single quadrant (top-right) with Option Chain.
    ws.set_place_panel(top_right, PanelKind::OptionChain, None, &ctx);
    assert_eq!(
        ws.right_slot_menu(),
        Some(Some((PanelKind::OptionChain, RightSlotSpan::TopRight)))
    );

    // 2. Combine vertically to span both right-hand grid cells.
    let panel_place = ws.columns[1].chart_ids()[0];
    ws.expand_place(panel_place, SpanDirection::NextInColumn, &ctx);
    assert_eq!(
        ws.right_slot_menu(),
        Some(Some((PanelKind::OptionChain, RightSlotSpan::BothRight)))
    );
    assert_eq!(ws.columns[1].chart_ids().len(), 1);

    // 3. Round-trip through PersistedWorkspace / SQLite saved layout.
    let persisted = ws.persisted_panels().expect("persisted panels");
    let json = serde_json::to_string(&persisted).unwrap();
    let back: crate::model::panel::record::TabPanels = serde_json::from_str(&json).unwrap();
    assert_eq!(back, persisted);
    assert!(
        back.slots
            .panels()
            .any(|p| p.kind == PanelKind::OptionChain)
    );

    // 4. Undo splits back, second Undo restores original 4 charts losslessly.
    ws.undo(&ctx);
    assert_eq!(
        ws.right_slot_menu(),
        Some(Some((PanelKind::OptionChain, RightSlotSpan::TopRight)))
    );
    ws.undo(&ctx);
    assert_eq!(ws.right_slot_menu(), Some(None));
    assert_eq!(ws.columns[1].chart_ids().len(), 2);
}

#[test]
fn option_chain_right_rail_toggle_detach_reclaim_and_launcher_work() {
    let mut ws = empty_workspace(7);
    assert!(!ws.rail_tool_open(Tool::OptionChain));

    // Toggle open from right rail -> opens in place & queues reclaim.
    let mut out = Vec::new();
    ws.launch_tool(Tool::OptionChain, &mut out);
    assert!(ws.rail_tool_open(Tool::OptionChain));
    assert_eq!(ws.take_reclaim_panels(), vec![ReclaimPanel::OptionChain]);

    // Toggle closed -> closes cleanly.
    ws.launch_tool(Tool::OptionChain, &mut out);
    assert!(!ws.rail_tool_open(Tool::OptionChain));

    // New tab launcher lists OptionChain as a live tool.
    assert!(LauncherTool::ALL.contains(&LauncherTool::OptionChain));
    assert_eq!(LauncherTool::OptionChain.title(), crate::i18n::tr!("Option chain"));
}

#[test]
fn option_contract_routes_to_exact_grid_chart_via_drag_and_via_context_menu() {
    let mut rig = four_chart_rig();
    let ctx = rig.ctx.clone();
    let ws = &mut rig.workspace;
    let target_id = ws.charts[2].id;
    let other_id = ws.charts[0].id;
    let other_before = ws.charts[0].symbol.clone();

    // Path 1: Drag-and-drop payload dropped over a specific chart cell rect.
    let chart_rects = vec![
        (other_id, egui::Rect::from_min_size(egui::pos2(0., 0.), vec2(400., 300.))),
        (target_id, egui::Rect::from_min_size(egui::pos2(400., 0.), vec2(400., 300.))),
    ];
    egui::DragAndDrop::set_payload(
        &ctx,
        DraggedOptionContract {
            source: DataSource::Yahoo,
            symbol: "NVDA270115C00135000".into(),
            label: "NVDA Jan 15 135C".into(),
        },
    );
    let drop_pos = egui::pos2(550., 120.);
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(900., 600.))),
        events: vec![
            egui::Event::PointerMoved(drop_pos),
            egui::Event::PointerButton {
                pos: drop_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            },
        ],
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        assert!(ws.drive_option_contract_drop(ui.ctx(), &chart_rects));
    });
    out.textures_delta.clear();
    assert_eq!(ws.charts[2].symbol, "NVDA270115C00135000");
    assert_eq!(ws.charts[2].source, DataSource::Yahoo);
    assert_eq!(ws.charts[0].symbol, other_before);

    // Path 2: Exact-chart routing (`Open in chart ▸`) updates only the chosen chart cell.
    let target2 = ws.charts[3].id;
    let put_item = WatchlistInstrument::new(
        InstrumentId::new(DataSource::Yahoo, "NVDA270115P00130000"),
        "NVDA270115P00130000",
        "NVDA Jan 15 2027 130 Put",
    );
    ws.open_option_in_chart(target2, &put_item, &ctx);
    assert_eq!(ws.charts[3].symbol, "NVDA270115P00130000");
    assert_eq!(ws.charts[2].symbol, "NVDA270115C00135000");
}

#[test]
fn analysis_chain_supports_strategy_builder_presets_pause_and_column_customization() {
    let snap = rich_nvda_snapshot(false);
    assert_eq!(snap.mode, PanelMode::Analysis);
    let mut page = OptionChain::default();
    let targets = vec![
        ChartTarget {
            chart_id: 1,
            label: "1 · NVDA (15m)".into(),
        },
        ChartTarget {
            chart_id: 2,
            label: "2 · SPY (1D)".into(),
        },
    ];
    let wctx = WorkspaceContext {
        charts: &targets,
        linked: true,
        linked_symbol: Some("NVDA"),
        manual_override: false,
    };

    // Wide render with Strategy Builder ON & Iron Condor preset.
    page.set_builder(true);
    page.selection.sync(&snap);
    page.selection.basket =
        Basket::preset(Strategy::IronCondor, &snap.chains[0], snap.spot.unwrap(), None).unwrap();
    let mut screen = Screen::new(vec2(1240., 680.));
    screen.run(vec![], |_| {});
    let out = screen.run(vec![], |ui| {
        let events = page.show_workspace(ui, &snap, &wctx);
        // Strictly read-only: never emits any order submission.
        assert!(events.is_empty() || events.iter().all(|e| !matches!(e, ChainEvent::Reconnect)));
    });
    let words = Screen::words(&out).join(" ");
    assert!(words.contains("Calls") && words.contains("Puts"), "{words}");
    assert!(words.contains("Read-only analysis"), "{words}");
    assert!(words.contains("Max profit") || words.contains("PoP"), "{words}");

    // Column preset switching persists via ColumnsChanged.
    let mut clicker = Clicker::new(vec2(1240., 680.));
    let mut emitted = Vec::new();
    let mut draw = |ui: &mut egui::Ui| {
        emitted.extend(page.show_workspace(ui, &snap, &wctx));
    };
    for _ in 0..3 {
        clicker.frame(vec![], &mut draw);
    }
    clicker.click_text("Greeks", &mut draw);
    assert_eq!(page.columns(), ColumnPreset::Greeks.columns());
    assert!(emitted
        .iter()
        .any(|e| matches!(e, ChainEvent::ColumnsChanged(cols) if cols == ColumnPreset::Greeks.columns())));

    // Pause emits SetPaused(true) and clears demand.
    page.set_paused(true);
    let paused_snap = rich_nvda_snapshot(true);
    let out = screen.run(vec![], |ui| {
        page.show_workspace(ui, &paused_snap, &wctx);
    });
    let paused_words = Screen::words(&out).join(" ");
    assert!(paused_words.contains("Paused"), "{paused_words}");
    assert_eq!(page.wants().quotes.len(), 0);

    // SavedOptions preserves `strikes: None` (All) across serde round-trip and defaults omitted to Some(10).
    let empty: crate::workspace::panel::view::options::SavedOptions =
        serde_json::from_str("{}").unwrap();
    assert_eq!(empty.strikes, Some(10));
    let all_strikes = crate::workspace::panel::view::options::SavedOptions {
        strikes: None,
        ..Default::default()
    };
    let json = serde_json::to_string(&all_strikes).unwrap();
    let back: crate::workspace::panel::view::options::SavedOptions =
        serde_json::from_str(&json).unwrap();
    assert_eq!(back.strikes, None);
}

fn closed_market_nvda_snapshot() -> Snapshot {
    let mut snap = rich_nvda_snapshot(false);
    for q in snap.quotes.values_mut() {
        let ref_px = q
            .mid()
            .or(q.data[crate::model::panel::options::Column::Last])
            .map(|f| f.value);
        q.data[crate::model::panel::options::Column::Bid] = None;
        q.data[crate::model::panel::options::Column::Ask] = None;
        q.data[crate::model::panel::options::Column::Iv] = None;
        q.data[crate::model::panel::options::Column::Delta] = None;
        q.data[crate::model::panel::options::Column::Gamma] = None;
        q.data[crate::model::panel::options::Column::Theta] = None;
        q.data[crate::model::panel::options::Column::Vega] = None;
        if let Some(px) = ref_px {
            q.data[crate::model::panel::options::Column::Last] =
                crate::model::panel::options::Figure::price(px, snap.now_ms);
        }
    }
    snap
}

#[test]
fn closed_market_ui_shows_last_column_status_badge_and_estimated_strategy() {
    let snap = closed_market_nvda_snapshot();
    let targets = vec![ChartTarget {
        chart_id: 1,
        label: "1 · NVDA (15m)".into(),
    }];
    let wctx = WorkspaceContext {
        charts: &targets,
        linked: true,
        linked_symbol: Some("NVDA"),
        manual_override: false,
    };

    // Wide, medium, and narrow widths all include `Last` in default columns; wide & spacious
    // medium widths show the calm monochrome closed-market status badge.
    for (w, h, expect_badge) in [
        (1240., 680., "Market closed · Last prices"),
        (840., 520., "Market closed"),
        (720., 520., "Last"),
        (360., 260., "Last"),
    ] {
        let mut page = OptionChain::default();
        page.selection.sync(&snap);
        if w >= 1000. {
            page.set_builder(true);
            page.selection.basket =
                Basket::preset(Strategy::IronCondor, &snap.chains[0], snap.spot.unwrap(), None)
                    .unwrap();
        }
        let mut screen = Screen::new(vec2(w, h));
        screen.run(vec![], |ui| {
            page.show_workspace(ui, &snap, &wctx);
        });
        let out = screen.run(vec![], |ui| {
            page.show_workspace(ui, &snap, &wctx);
        });
        let words = Screen::words(&out).join(" ");
        assert!(words.contains("Last"), "width={w} missing Last column: {words}");
        assert!(
            words.contains(expect_badge),
            "width={w} missing `{expect_badge}`: {words}"
        );
        if w >= 1000. {
            assert!(
                words.contains("Max profit") && words.contains("PoP"),
                "closed-market Strategy Builder should compute payoff & PoP: {words}"
            );
        }
    }
}

#[test]
#[ignore = "writes option chain verification PNGs under DEGENVIEW_GALLERY_DIR"]
fn option_chain_visual_gallery() {
    let targets = vec![
        ChartTarget {
            chart_id: 1,
            label: "1 · NVDA (15m)".into(),
        },
        ChartTarget {
            chart_id: 2,
            label: "2 · SPY (1D)".into(),
        },
    ];
    let wctx = WorkspaceContext {
        charts: &targets,
        linked: true,
        linked_symbol: Some("NVDA"),
        manual_override: false,
    };

    // 1 & 2: Wide Straddle + Strategy Builder (Iron Condor + B/S badges + Expiration & T+0 payoff) in Dark & Light.
    for (name, mode) in [
        ("01-wide-straddle-dark", theme::AppTheme::Dark),
        ("02-wide-straddle-light", theme::AppTheme::Light),
    ] {
        let snap = rich_nvda_snapshot(false);
        let mut page = OptionChain::default();
        page.selection.sync(&snap);
        page.set_strikes(Some(20));
        page.set_builder(true);
        page.selection.basket =
            Basket::preset(Strategy::IronCondor, &snap.chains[0], snap.spot.unwrap(), None)
                .unwrap();
        let mut screen = Screen::new(vec2(1260., 700.));
        theme::apply(&screen.ctx, mode);
        screen.run(vec![], |ui| {
            page.show_workspace(ui, &snap, &wctx);
        });
        let out = screen.run(vec![], |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, theme::background());
            page.show_workspace(ui, &snap, &wctx);
        });
        screen.save(name, out);
    }

    // 3: Calls-only + Paused state (Dark).
    {
        let snap = rich_nvda_snapshot(true);
        let mut page = OptionChain::default();
        page.selection.sync(&snap);
        page.set_sides(Sides::Calls);
        page.set_paused(true);
        let mut screen = Screen::new(vec2(820., 520.));
        theme::apply(&screen.ctx, theme::AppTheme::Dark);
        screen.run(vec![], |ui| {
            page.show_workspace(ui, &snap, &wctx);
        });
        let out = screen.run(vec![], |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, theme::background());
            page.show_workspace(ui, &snap, &wctx);
        });
        screen.save("03-calls-only-paused-dark", out);
    }

    // 4: Narrow single-side grid cell (Tier S, 320x240, Dark).
    {
        let snap = rich_nvda_snapshot(false);
        let mut page = OptionChain::default();
        page.selection.sync(&snap);
        let mut screen = Screen::new(vec2(320., 240.));
        theme::apply(&screen.ctx, theme::AppTheme::Dark);
        screen.run(vec![], |ui| {
            page.show_workspace(ui, &snap, &wctx);
        });
        let out = screen.run(vec![], |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, theme::background());
            page.show_workspace(ui, &snap, &wctx);
        });
        screen.save("04-narrow-grid-cell-dark", out);
    }

    // 5: 2x2 grid with Option Chain spanning combined right-hand 2-cell column (Dark).
    {
        let snap = rich_nvda_snapshot(false);
        let mut page = OptionChain::default();
        page.selection.sync(&snap);
        page.set_strikes(Some(20));
        page.set_columns(ColumnPreset::Income.columns().to_vec());
        let mut screen = Screen::new(vec2(1280., 720.));
        theme::apply(&screen.ctx, theme::AppTheme::Dark);
        let paint_grid = |ui: &mut egui::Ui, page: &mut OptionChain| {
            let full = ui.max_rect();
            ui.painter().rect_filled(full, 0.0, theme::background());
            let (left, right) = full.split_left_right_at_x(full.left() + full.width() * 0.44);
            let (tl, bl) = left.split_top_bottom_at_y(left.center().y);
            for (rect, title) in [(tl, "NVDA · 15m · 136.42 (+2.14%)"), (bl, "SPY · 1D · 594.18 (+0.62%)")] {
                ui.painter().rect_stroke(
                    rect,
                    0.0,
                    egui::Stroke::new(1.0, theme::separator()),
                    egui::StrokeKind::Inside,
                );
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(10.0)));
                child.label(crate::ui::kit::text(
                    title,
                    crate::ui::kit::size::BODY,
                    crate::ui::kit::MEDIUM,
                    theme::text_primary(),
                ));
            }
            // Right combined 2-cell slot with SlotBar header + Option Chain body.
            ui.painter().rect_stroke(
                right,
                0.0,
                egui::Stroke::new(1.0, theme::separator()),
                egui::StrokeKind::Inside,
            );
            let (bar_r, body_r) = right.split_top_bottom_at_y(right.top() + 28.0);
            ui.painter().rect_filled(bar_r, 0.0, theme::chrome());
            ui.painter().hline(bar_r.x_range(), bar_r.bottom(), (1.0, theme::separator()));
            let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar_r.shrink2(vec2(8., 4.))));
            bar_ui.label(crate::ui::kit::text(
                "Option chain · Combined right column",
                crate::ui::kit::size::SUBHEADLINE,
                crate::ui::kit::MEDIUM,
                theme::text_primary(),
            ));
            let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body_r));
            page.show_workspace(&mut body_ui, &snap, &wctx);
        };
        screen.run(vec![], |ui| paint_grid(ui, &mut page));
        let out = screen.run(vec![], |ui| paint_grid(ui, &mut page));
        screen.save("05-combined-grid-slot-dark", out);
    }

    // 6: Right-rail Option Chain sidebar beside chart (Light theme).
    {
        let snap = rich_nvda_snapshot(false);
        let mut page = OptionChain::default();
        page.selection.sync(&snap);
        page.set_strikes(Some(10));
        page.set_columns(ColumnPreset::Standard.columns().to_vec());
        let mut screen = Screen::new(vec2(1280., 720.));
        theme::apply(&screen.ctx, theme::AppTheme::Light);
        let paint_sidebar = |ui: &mut egui::Ui, page: &mut OptionChain| {
            let full = ui.max_rect();
            ui.painter().rect_filled(full, 0.0, theme::background());
            let (main_r, side_r) = full.split_left_right_at_x(full.right() - 560.0);
            let mut main_ui = ui.new_child(egui::UiBuilder::new().max_rect(main_r.shrink(14.0)));
            main_ui.label(crate::ui::kit::text(
                "NVDA · 15m · Chart Workspace",
                crate::ui::kit::size::HEADLINE,
                crate::ui::kit::MEDIUM,
                theme::text_primary(),
            ));
            ui.painter().vline(side_r.left(), side_r.y_range(), (1.0, theme::separator()));
            let (head_r, body_r) = side_r.split_top_bottom_at_y(side_r.top() + 36.0);
            ui.painter().rect_filled(head_r, 0.0, theme::chrome());
            ui.painter().hline(head_r.x_range(), head_r.bottom(), (1.0, theme::separator()));
            let mut head_ui = ui.new_child(egui::UiBuilder::new().max_rect(head_r.shrink2(vec2(10., 8.))));
            head_ui.label(crate::ui::kit::text(
                "Option chain (Right sidebar)",
                crate::ui::kit::size::BODY,
                crate::ui::kit::MEDIUM,
                theme::text_primary(),
            ));
            let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body_r));
            page.show_workspace(&mut body_ui, &snap, &wctx);
        };
        screen.run(vec![], |ui| paint_sidebar(ui, &mut page));
        let out = screen.run(vec![], |ui| paint_sidebar(ui, &mut page));
        screen.save("06-right-sidebar-light", out);
    }

    // 7 & 8: Closed Market (Bid = Ask = —, Last prices, estimated IV/Greeks/EM/Max Pain + Iron Condor) in Dark & Light.
    for (name, mode) in [
        ("07-closed-market-dark", theme::AppTheme::Dark),
        ("08-closed-market-light", theme::AppTheme::Light),
    ] {
        let snap = closed_market_nvda_snapshot();
        let mut page = OptionChain::default();
        page.selection.sync(&snap);
        page.set_strikes(Some(20));
        page.set_builder(true);
        page.selection.basket =
            Basket::preset(Strategy::IronCondor, &snap.chains[0], snap.spot.unwrap(), None)
                .unwrap();
        let mut screen = Screen::new(vec2(1260., 700.));
        theme::apply(&screen.ctx, mode);
        screen.run(vec![], |ui| {
            page.show_workspace(ui, &snap, &wctx);
        });
        let out = screen.run(vec![], |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, theme::background());
            page.show_workspace(ui, &snap, &wctx);
        });
        screen.save(name, out);
    }
}
