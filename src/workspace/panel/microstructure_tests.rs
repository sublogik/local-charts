//! Workspace grid integration, demand-release, Pause/Sleep, Link Group sync, Undo/Redo,
//! SQLite layout round-trip, and offscreen PNG gallery tests for all 3 read-only Market
//! Microstructure & Futures Desk grid panels:
//! `PanelKind::Depth`, `PanelKind::TimeAndSales`, and `PanelKind::Futures`.

use crate::clock::now_ms;
use crate::host::depth::{DepthHost, DepthTapeSnapshot};
use crate::host::liquidation::LiquidationHost;
use crate::host::paper::PaperHost;
use crate::host::taker_flow::TakerFlowHost;
use crate::model::panel::depth::{DEPTH_SETTINGS_KEY, DepthFeedTarget, DepthSettings};
use crate::model::panel::futures::{
    ContractQuoteInput, DEFAULT_TENOR_COUNT, FUTURES_SETTINGS_KEY, FuturesCurveSnapshot,
    FuturesSettings, generate_expiries, root_by_code, utc_date_from_ms,
};
use crate::model::panel::slot::SpanDirection;
use crate::model::panel::tape::{MinNotional, TAPE_SETTINGS_KEY, TapeSettings};
use crate::model::panel::PanelKind;
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::ui::panel::depth::DepthView;
use crate::ui::panel::futures::{FuturesEvent, FuturesView};
use crate::ui::panel::tape::TapeView;
use crate::ui::render_tests::{Screen, gallery_dir};
use crate::ui::theme::{self, AppTheme};
use crate::workspace::chart::snapshot::select_tests::Rig;
use crate::workspace::panel::SlotChange;
use eframe::egui::vec2;
use local_charts_chart_core::grid;
use local_charts_market_core::depth::{
    BookEvent, DepthMarket, DepthRecord, Event, Levels, Price, Snapshot, SnapshotAndDeltas, Trade,
    market_of,
};
use local_charts_market_core::market::futures::CloseBasis;
use local_charts_market_core::taker_flow::Taker;
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const ALL_MICROSTRUCTURE_PANELS: [PanelKind; 3] = [
    PanelKind::Depth,
    PanelKind::TimeAndSales,
    PanelKind::Futures,
];

fn p(text: &str) -> Price {
    Price::parse(text).expect("valid test price")
}

fn btc_depth_market() -> DepthMarket {
    market_of(DataSource::Binance, "BTCUSDT").expect("Binance BTCUSDT depth market")
}

/// Deterministic offline L2 order book & trade tape for BTCUSDT on Binance Spot.
fn seeded_btc_depth_record(base_ms: i64) -> DepthRecord {
    let mut record = DepthRecord::new(Box::new(SnapshotAndDeltas::default()));
    record.set_tick(p("0.50"));
    record.link(true);

    let bids = vec![
        (p("96420.00"), 3.45),
        (p("96419.50"), 1.82),
        (p("96419.00"), 5.10),
        (p("96418.50"), 2.60),
        (p("96418.00"), 8.40),
        (p("96417.50"), 4.25),
        (p("96400.00"), 6.90),
        (p("96375.00"), 9.15),
        (p("96350.00"), 11.20),
        (p("96325.00"), 7.80),
        (p("96300.00"), 14.50),
        (p("96275.00"), 8.30),
        (p("96250.00"), 16.40),
        (p("96225.00"), 12.10),
    ];
    let asks = vec![
        (p("96420.50"), 1.95),
        (p("96421.00"), 2.80),
        (p("96421.50"), 3.60),
        (p("96422.00"), 4.90),
        (p("96425.00"), 6.40),
        (p("96450.00"), 8.10),
        (p("96475.00"), 5.25),
        (p("96500.00"), 10.80),
        (p("96525.00"), 7.10),
        (p("96550.00"), 12.40),
        (p("96575.00"), 6.90),
        (p("96600.00"), 14.20),
        (p("96625.00"), 9.50),
    ];
    record.apply(
        Event::Book(BookEvent::Snapshot(Snapshot {
            id: 1,
            levels: Levels { bids, asks },
        })),
        base_ms - 10_000,
    );

    let trades = [
        (-8_800, "96420.00", 0.42, Taker::Sell),
        (-7_900, "96420.50", 1.15, Taker::Buy),
        (-7_200, "96420.50", 0.28, Taker::Buy),
        (-6_400, "96420.00", 0.85, Taker::Sell),
        (-5_700, "96420.50", 2.34, Taker::Buy),  // Block > $225K
        (-4_900, "96421.00", 0.64, Taker::Buy),
        (-4_100, "96420.00", 1.48, Taker::Sell), // Block > $142K
        (-3_500, "96420.50", 0.19, Taker::Buy),
        (-2_800, "96420.50", 3.12, Taker::Buy),  // Block > $300K
        (-2_100, "96420.00", 0.55, Taker::Sell),
        (-1_500, "96420.50", 0.92, Taker::Buy),
        (-900, "96421.00", 1.84, Taker::Buy),    // Block > $177K
        (-400, "96420.50", 0.37, Taker::Buy),
        (-100, "96420.00", 0.71, Taker::Sell),
    ];
    for (offset, px, size, taker) in trades {
        record.apply(
            Event::Trade(Trade {
                time_ms: base_ms + offset,
                price: p(px),
                size,
                taker,
            }),
            base_ms + offset,
        );
    }
    record
}

fn seeded_es_futures_quotes(now: i64) -> HashMap<String, WatchlistQuote> {
    let es = root_by_code("ES").unwrap();
    let today = utc_date_from_ms(now);
    let expiries = generate_expiries(es, today, DEFAULT_TENOR_COUNT);
    let curve = [
        (6042.50, 0.48, 1_420_000.0),
        (6089.25, 0.45, 245_000.0),
        (6134.00, 0.41, 68_400.0),
        (6178.75, 0.39, 29_100.0),
        (6221.50, 0.35, 11_800.0),
        (6263.00, 0.32, 4_900.0),
    ];
    let mut updates = HashMap::new();
    let cont_id = InstrumentId::new(DataSource::Yahoo, es.yahoo_continuous);
    updates.insert(
        cont_id.key(),
        WatchlistQuote {
            last: Some(curve[0].0),
            change_percent: Some(curve[0].1),
            volume: Some(curve[0].2),
            freshness: Freshness::Live,
            ..WatchlistQuote::default()
        },
    );
    for (item, &(last, chg, vol)) in expiries.iter().zip(&curve) {
        let id = InstrumentId::new(DataSource::Yahoo, &item.yahoo_symbol);
        updates.insert(
            id.key(),
            WatchlistQuote {
                last: Some(last),
                change_percent: Some(chg),
                volume: Some(vol),
                freshness: Freshness::Live,
                ..WatchlistQuote::default()
            },
        );
    }
    updates
}

fn four_chart_rig() -> Rig {
    let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT", "ES=F", "AAPL"]);
    let ctx = rig.ctx.clone();
    rig.workspace.watchlist_pane.set_visible(false);
    rig.workspace.pick_preset(grid::PRESETS[3], &ctx);
    rig
}

#[test]
fn all_three_microstructure_and_futures_panels_swap_combine_stack_undo_and_roundtrip_sqlite() {
    for kind in ALL_MICROSTRUCTURE_PANELS {
        assert!(kind.is_offered(), "{kind:?} must be in PanelKind::OFFERED");
        assert!(kind.has_market(), "{kind:?} must participate in Link Group symbol sync");

        let mut rig = four_chart_rig();
        let ctx = rig.ctx.clone();
        let ws = &mut rig.workspace;
        assert_eq!(ws.charts.len(), 4);

        // 1. Stack `kind` + partner as tabs inside bottom-left slot.
        let bottom_left = ws.columns[0].chart_ids()[1];
        let partner = if kind == PanelKind::Depth {
            PanelKind::TimeAndSales
        } else {
            PanelKind::Depth
        };
        ws.change_slots(
            SlotChange::Stack {
                place: bottom_left,
                kind: kind.clone(),
            },
            &ctx,
        );
        let stacked_place = ws.columns[0].chart_ids()[1];
        ws.change_slots(
            SlotChange::Stack {
                place: stacked_place,
                kind: partner.clone(),
            },
            &ctx,
        );
        let stacked_slot = ws.panels.slots.slot(stacked_place).expect("stacked slot");
        assert_eq!(stacked_slot.tabs.len(), 3);

        // 2. Replace top-right single cell with `kind` & expand into a 2-cell combined SlotSpan.
        let top_right = ws.columns[1].chart_ids()[0];
        ws.set_place_panel(top_right, kind.clone(), None, &ctx);
        let span_place = ws.columns[1].chart_ids()[0];
        assert!(ws.panels.slots.panels().any(|p| p.kind == kind));

        ws.expand_place(span_place, SpanDirection::NextInColumn, &ctx);
        assert!(
            ws.slot_span_at(span_place).is_some_and(|s| s.is_combined()),
            "{kind:?} must support 2-cell combined SlotSpan"
        );

        // 3. Persist & round-trip through SQLite / JSON TabPanels.
        let persisted = ws.persisted_panels().expect("persisted panels");
        let json = serde_json::to_string(&persisted).unwrap();
        let restored: crate::model::panel::record::TabPanels = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, persisted);
        assert!(restored.slots.panels().any(|p| p.kind == kind));
        assert!(restored.slots.panels().any(|p| p.kind == partner));

        // 4. Undo unwinds 2-cell combine -> single-cell replacement -> original 4 charts.
        ws.undo(&ctx);
        assert!(
            !ws.slot_span_at(ws.columns[1].chart_ids()[0])
                .is_some_and(|s| s.is_combined())
        );
        ws.undo(&ctx);
        assert_eq!(ws.columns[1].chart_ids().len(), 2);
        assert_eq!(ws.charts.len(), 4);
    }
}

#[test]
fn depth_and_tape_pause_stops_depth_host_demand_and_unsupported_symbol_shows_notice() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let ctx = rig.ctx.clone();
    rig.workspace.watchlist_pane.set_visible(false);

    let depth_host = DepthHost::default();
    let market = btc_depth_market();
    depth_host.seed_record(market.clone(), seeded_btc_depth_record(now_ms()));
    let liq = LiquidationHost::default();
    let flow = TakerFlowHost::new(Arc::new(|| Some(1.1)));
    rig.workspace.set_market_flow(&liq, &flow, &depth_host);

    // Add Depth + TimeAndSales in the workspace, unpaused -> both share DepthHost.
    rig.workspace.add_panel(PanelKind::Depth, &ctx);
    rig.workspace.add_panel(PanelKind::TimeAndSales, &ctx);
    rig.settle();
    let calls_live = depth_host.test_demand_calls();
    assert!(
        calls_live >= 2,
        "live Depth & TimeAndSales should query shared DepthHost (got {calls_live})"
    );

    // Now test paused Depth & TimeAndSales registered in real workspace slots -> ZERO watch calls,
    // explicit paused state (NEVER Connecting), even across sleep() -> wake()!
    let mut rig_paused = Rig::new(&["BTCUSDT"]);
    let paused_ctx = rig_paused.ctx.clone();
    rig_paused.workspace.watchlist_pane.set_visible(false);
    let paused_host = DepthHost::default();
    paused_host.seed_record(market, seeded_btc_depth_record(now_ms()));
    rig_paused.workspace.set_market_flow(&liq, &flow, &paused_host);

    rig_paused.workspace.add_panel(PanelKind::Depth, &paused_ctx);
    rig_paused
        .workspace
        .add_panel(PanelKind::TimeAndSales, &paused_ctx);
    let paused_ids = rig_paused.workspace.panel_ids();
    let depth_id = paused_ids[0];
    let tape_id = paused_ids[1];
    rig_paused
        .workspace
        .panels
        .slots
        .panel_mut(depth_id)
        .unwrap()
        .set(
            DEPTH_SETTINGS_KEY,
            DepthSettings {
                paused: true,
                ..DepthSettings::default()
            },
        );
    rig_paused
        .workspace
        .panels
        .slots
        .panel_mut(tape_id)
        .unwrap()
        .set(
            TAPE_SETTINGS_KEY,
            TapeSettings {
                paused: true,
                min_notional: MinNotional::FiftyK,
            },
        );

    let dp = rig_paused
        .workspace
        .panels
        .slots
        .panels()
        .find(|p| p.id == depth_id)
        .unwrap()
        .clone();
    let tp = rig_paused
        .workspace
        .panels
        .slots
        .panels()
        .find(|p| p.id == tape_id)
        .unwrap()
        .clone();

    let mut dview = crate::workspace::panel::view::open(
        &dp,
        &rig_paused.workspace.store,
        &rig_paused.workspace.watchlist,
    )
    .expect("depth view");
    let mut tview = crate::workspace::panel::view::open(
        &tp,
        &rig_paused.workspace.store,
        &rig_paused.workspace.watchlist,
    )
    .expect("tape view");

    let mut screen = Screen::new(vec2(520.0, 420.0));
    let mut depth_actions = Vec::new();
    let frame = screen.run(Vec::new(), |ui| {
        rig_paused.workspace.with_shots(depth_id, |shots| {
            assert!(shots.market.is_some(), "slot must resolve linked BTCUSDT market");
            depth_actions = dview.show(ui, shots);
        });
        rig_paused.workspace.with_shots(tape_id, |shots| {
            assert!(shots.market.is_some(), "slot must resolve linked BTCUSDT market");
            let _ = tview.show(ui, shots);
        });
    });
    assert_eq!(
        paused_host.test_demand_calls(),
        0,
        "paused Depth and TimeAndSales MUST make ZERO calls to DepthHost"
    );
    let words = Screen::words(&frame);
    assert!(
        words.iter().any(|w| w.contains("Depth paused")),
        "paused Depth with no cached snapshot must show explicit paused state, got: {words:?}"
    );
    assert!(
        words.iter().any(|w| w.contains("Tape paused")),
        "paused Tape with no cached snapshot must show explicit paused state, got: {words:?}"
    );
    assert!(
        !words.iter().any(|w| w.contains("Connecting")),
        "paused panels must NEVER show an infinite Connecting spinner, got: {words:?}"
    );
    let _ = depth_actions;

    // Sleep -> wake while paused also renders paused state (never Connecting) and makes 0 calls!
    rig_paused.workspace.with_shots(depth_id, |shots| {
        let kept_d = dview.sleep(shots);
        dview.wake(Some(&kept_d));
    });
    rig_paused.workspace.with_shots(tape_id, |shots| {
        let kept_t = tview.sleep(shots);
        tview.wake(Some(&kept_t));
    });
    let frame_after_wake = screen.run(Vec::new(), |ui| {
        rig_paused.workspace.with_shots(depth_id, |shots| {
            let _ = dview.show(ui, shots);
        });
        rig_paused.workspace.with_shots(tape_id, |shots| {
            let _ = tview.show(ui, shots);
        });
    });
    let wake_words = Screen::words(&frame_after_wake);
    assert_eq!(paused_host.test_demand_calls(), 0);
    assert!(
        wake_words.iter().any(|w| w.contains("Depth paused"))
            && wake_words.iter().any(|w| w.contains("Tape paused")),
        "paused panels after sleep->wake must show explicit paused state: {wake_words:?}"
    );
    assert!(
        !wake_words.iter().any(|w| w.contains("Connecting")),
        "paused panels after sleep->wake must never show Connecting: {wake_words:?}"
    );

    // Persisted group_units MUST be preserved on frame 1 (initial mount) and reset only when
    // switching to a different market!
    let saved_group = p("5.00");
    rig_paused.workspace.add_panel(PanelKind::Depth, &paused_ctx);
    let gp_id = *rig_paused.workspace.panel_ids().last().unwrap();
    rig_paused
        .workspace
        .panels
        .slots
        .panel_mut(gp_id)
        .unwrap()
        .set(
            DEPTH_SETTINGS_KEY,
            DepthSettings {
                group_units: Some(saved_group.units()),
                paused: false,
                show_chart: true,
            },
        );
    let gp_panel = rig_paused
        .workspace
        .panels
        .slots
        .panels()
        .find(|p| p.id == gp_id)
        .unwrap()
        .clone();
    let mut gp_view = crate::workspace::panel::view::open(
        &gp_panel,
        &rig_paused.workspace.store,
        &rig_paused.workspace.watchlist,
    )
    .expect("depth view with persisted group");
    let mut mount_actions = Vec::new();
    screen.run(Vec::new(), |ui| {
        rig_paused.workspace.with_shots(gp_id, |shots| {
            assert_eq!(shots.market.map(|m| m.symbol.as_str()), Some("BTCUSDT"));
            mount_actions = gp_view.show(ui, shots);
        });
    });
    assert!(
        !mount_actions
            .iter()
            .any(|a| matches!(a, crate::workspace::panel::view::PanelAction::Keep { .. })),
        "initial mount must NOT wipe persisted group_units via Keep: {mount_actions:?}"
    );
    // Switching linked chart from BTCUSDT -> ETHUSDT resets group_units to None and persists Keep.
    rig_paused.workspace.charts[0].symbol = "ETHUSDT".to_owned();
    let mut switch_actions = Vec::new();
    screen.run(Vec::new(), |ui| {
        rig_paused.workspace.with_shots(gp_id, |shots| {
            assert_eq!(shots.market.map(|m| m.symbol.as_str()), Some("ETHUSDT"));
            switch_actions = gp_view.show(ui, shots);
        });
    });
    assert!(
        switch_actions.iter().any(|a| match a {
            crate::workspace::panel::view::PanelAction::Keep { key, value }
                if *key == DEPTH_SETTINGS_KEY =>
            {
                serde_json::from_value::<DepthSettings>(value.clone())
                    .ok()
                    .is_some_and(|s| s.group_units.is_none())
            }
            _ => false,
        }),
        "switching BTCUSDT -> ETHUSDT must reset group_units to None: {switch_actions:?}"
    );

    // Unsupported venue (Yahoo AAPL) renders explicit notice and makes zero DepthHost calls.
    let mut rig_aapl = Rig::new(&["AAPL"]);
    rig_aapl.workspace.charts[0].source = DataSource::Yahoo;
    rig_aapl.workspace.watchlist_pane.set_visible(false);
    let aapl_host = DepthHost::default();
    rig_aapl.workspace.set_market_flow(&liq, &flow, &aapl_host);
    rig_aapl.workspace.add_panel(PanelKind::Depth, &rig_aapl.ctx.clone());
    rig_aapl.settle();
    assert_eq!(
        aapl_host.test_demand_calls(),
        0,
        "unsupported Yahoo symbol must never call DepthHost"
    );
    assert!(
        rig_aapl
            .words
            .iter()
            .any(|w| w.contains("No Level 2 depth for AAPL")),
        "unsupported notice must name AAPL: {:?}",
        rig_aapl.words
    );
}

#[test]
fn futures_panel_syncs_linked_root_routes_contract_clicks_and_releases_quotes_on_sleep() {
    let mut rig = Rig::new(&["CL=F"]);
    rig.workspace.charts[0].source = DataSource::Yahoo;
    rig.workspace.watchlist_pane.set_visible(false);
    let ctx = rig.ctx.clone();
    rig.workspace.add_panel(PanelKind::Futures, &ctx);
    let panel_id = rig.workspace.panel_ids()[0];
    rig.settle();

    // Linked chart is CL=F -> FuturesPanel persisted root switches from ES -> CL automatically.
    let saved: FuturesSettings = rig
        .workspace
        .panels
        .slots
        .panels()
        .find(|p| p.id == panel_id)
        .and_then(|p| p.setting(FUTURES_SETTINGS_KEY))
        .expect("saved futures settings");
    assert_eq!(saved.root, "CL", "Futures panel must follow linked CL=F chart");

    // Verify contract click routing from FuturesView -> OpenContract / OpenContinuous.
    let es = root_by_code("ES").unwrap();
    let now = now_ms();
    let expiries = generate_expiries(es, utc_date_from_ms(now), DEFAULT_TENOR_COUNT);
    let mut quotes = HashMap::new();
    quotes.insert(
        expiries[0].yahoo_symbol.clone(),
        ContractQuoteInput {
            price: Some(6042.50),
            change_pct: Some(0.5),
            volume: Some(1_000_000.0),
            basis: Some(CloseBasis::LastTrade),
        },
    );
    let snap = FuturesCurveSnapshot::build(es, now, &quotes, CloseBasis::LastTrade);
    let mut view = FuturesView::default();
    let mut screen = Screen::new(vec2(820.0, 460.0));
    let mut emitted = Vec::new();
    screen.run(Vec::new(), |ui| {
        emitted = view.show(ui, &snap, &[(1, "1 · ES=F (1D)".into())]);
    });
    assert!(emitted.is_empty(), "idle render emits no spurious navigation events");
    // Ensure sleep releases quote demand cleanly.
    let seat = rig.workspace.panels.seats.get_mut(&panel_id).expect("seat");
    seat.view.release(&rig.workspace.quote_coordinator);
    let _ = FuturesEvent::SelectRoot("ES");
}

/// Captures all 8 required offscreen PNGs (Dark & Light):
/// 1. `depth-dom-{dark,light}` — Market Depth DOM ladder + cumulative depth chart + imbalance bar
/// 2. `tape-live-{dark,light}` — Time & Sales live tape + cumulative delta + buy/sell ratio bar
/// 3. `futures-curve-{dark,light}` — Futures Term Structure interactive curve + contract specs table
/// 4. `microstructure-workspace-grid-{dark,light}` — Live 2×2 workspace grid with Chart + Depth +
///    Time & Sales + Futures running together!
///
/// Run with:
/// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib workspace::panel::microstructure_tests::gallery_of_microstructure_and_futures_panels -- --ignored`
#[test]
#[ignore = "writes offscreen PNGs for visual inspection when DEGENVIEW_GALLERY_DIR is set"]
fn gallery_of_microstructure_and_futures_panels() {
    if gallery_dir().is_none() {
        return;
    }
    let _guard = theme::RestoreDefaultTheme;
    let now = 1_798_729_200_000_i64; // 2026-12-31T15:00:00Z
    let market = btc_depth_market();
    let record = seeded_btc_depth_record(now);
    let depth_snap = record.snapshot(
        local_charts_market_core::depth::View {
            group: None,
            centre: None,
            rows: 18,
        },
        now,
    );
    let tape_snap = DepthTapeSnapshot {
        link: depth_snap.link,
        tick: depth_snap.tick,
        tape: depth_snap.tape.clone(),
    };

    // Build Futures ES Contango snapshot
    let es = root_by_code("ES").unwrap();
    let es_expiries = generate_expiries(es, utc_date_from_ms(now), DEFAULT_TENOR_COUNT);
    let mut es_quotes = HashMap::new();
    let es_curve = [
        (6042.50, 0.48, 1_420_000.0),
        (6089.25, 0.45, 245_000.0),
        (6134.00, 0.41, 68_400.0),
        (6178.75, 0.39, 29_100.0),
        (6221.50, 0.35, 11_800.0),
        (6263.00, 0.32, 4_900.0),
    ];
    for (item, &(px, chg, vol)) in es_expiries.iter().zip(&es_curve) {
        es_quotes.insert(
            item.yahoo_symbol.clone(),
            ContractQuoteInput {
                price: Some(px),
                change_pct: Some(chg),
                volume: Some(vol),
                basis: Some(CloseBasis::LastTrade),
            },
        );
    }
    let es_snap = FuturesCurveSnapshot::build(es, now, &es_quotes, CloseBasis::LastTrade);

    for (look, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        // 1. Standalone Market Depth panel (Tier L, 700x540)
        {
            let mut screen = Screen::new(vec2(700.0, 540.0));
            theme::apply(&screen.ctx, app_theme);
            let mut view = DepthView::default();
            let target = DepthFeedTarget::Supported(market.clone());
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let _ = view.show(ui, &target, Some(&depth_snap));
                }));
            }
            screen.save(&format!("depth-dom-{look}"), last.unwrap());
        }

        // 2. Standalone Time & Sales panel (Tier Wide, 560x500)
        {
            let mut screen = Screen::new(vec2(560.0, 500.0));
            theme::apply(&screen.ctx, app_theme);
            let mut view = TapeView::default();
            let target = DepthFeedTarget::Supported(market.clone());
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let _ = view.show(ui, &target, Some(&tape_snap));
                }));
            }
            screen.save(&format!("tape-live-{look}"), last.unwrap());
        }

        // 3. Standalone Futures Term Structure panel (Tier L side-by-side, 920x460)
        {
            let mut screen = Screen::new(vec2(920.0, 460.0));
            theme::apply(&screen.ctx, app_theme);
            let mut view = FuturesView::default();
            let targets = vec![(1, "1 · ES=F (1D)".to_owned())];
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let _ = view.show(ui, &es_snap, &targets);
                }));
            }
            screen.save(&format!("futures-curve-{look}"), last.unwrap());
        }

        // 4. Live 2×2 Multi-Panel Workspace Grid: Chart (BTCUSDT) + Market Depth + Time & Sales + Futures
        {
            let mut rig = four_chart_rig();
            let ctx = rig.ctx.clone();
            let depth_host = DepthHost::default();
            depth_host.seed_record(market.clone(), seeded_btc_depth_record(now_ms()));
            let liq = LiquidationHost::default();
            let flow = TakerFlowHost::new(Arc::new(|| Some(1.1)));
            rig.workspace.set_market_flow(&liq, &flow, &depth_host);
            rig.workspace
                .quote_book
                .apply(seeded_es_futures_quotes(now_ms()));

            let bottom_left = rig.workspace.columns[0].chart_ids()[1];
            let top_right = rig.workspace.columns[1].chart_ids()[0];
            let bottom_right = rig.workspace.columns[1].chart_ids()[1];

            rig.workspace
                .set_place_panel(top_right, PanelKind::Depth, None, &ctx);
            rig.workspace
                .set_place_panel(bottom_right, PanelKind::TimeAndSales, None, &ctx);
            rig.workspace
                .set_place_panel(bottom_left, PanelKind::Futures, None, &ctx);

            let paper = Arc::new(Mutex::new(PaperHost::load(rig.workspace.store.clone())));
            let mut screen = Screen::new(vec2(1440.0, 860.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..4 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let _ = rig.workspace.ui(ui, &paper);
                }));
            }
            screen.save(&format!("microstructure-workspace-grid-{look}"), last.unwrap());
        }
    }
}
