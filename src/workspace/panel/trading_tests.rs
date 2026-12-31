//! Workspace grid integration, privacy-mode fail-closed, Link Group symbol sync, Undo/Redo,
//! SQLite layout round-trip, and offscreen live multi-panel workspace grid tests for all 4
//! read-only Trading Desk grid panels:
//! `PanelKind::Positions`, `PanelKind::Orders`, `PanelKind::Trades`, `PanelKind::Balances`.

use crate::model::panel::trading::orders::{OrderBucket, OrdersFilter, PlanBracket, build_order_rows};
use crate::model::panel::{Panel, PanelKind};
use crate::model::panel::sleep::Kept;
use crate::model::panel::slot::SpanDirection;
use crate::model::paper::{
    PaperAccount, PaperFill, PaperFillPriceSource, PaperInstrument, PaperOrder, PaperOrderRole,
    PaperOrderSide, PaperOrderStatus, PaperOrderType, PaperPosition, PaperQuote, PaperTimeInForce,
    PaperTradingSnapshot,
};
use crate::model::watchlist::quote::WatchlistQuote;
use crate::store::Store;
use crate::store::portfolio::PRIVACY_KEY;
use crate::trading::ibkr::balances::Rates as IbkrRates;
use crate::trading::ibkr::contract::{AssetKind as IbkrAssetKind, Contract as IbkrContract, ContractId};
use crate::trading::ibkr::event::{OrderNews, PositionNews, Results};
use crate::trading::ibkr::snapshot::{Figures, Order as IbkrOrder, Position as IbkrPosition, Status as IbkrOrderStatus};
use crate::trading::ibkr::standing::AccountId;
use crate::trading::ibkr::trade::{Origin as IbkrOrigin, Side as IbkrSide};
use crate::ui::render_tests::{Screen, gallery_dir};
use crate::ui::theme::{self, AppTheme};
use crate::workspace::chart::snapshot::select_tests::Rig;
use crate::workspace::panel::SlotChange;
use crate::workspace::panel::view::trading::{
    IbkrOrderIdIndex, TradingDeskFeed, project_ibkr_order, project_ibkr_position,
};
use eframe::egui::vec2;
use local_charts_chart_core::grid;
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const ALL_TRADING_PANELS: [PanelKind; 4] = [
    PanelKind::Positions,
    PanelKind::Orders,
    PanelKind::Trades,
    PanelKind::Balances,
];

fn four_chart_rig() -> Rig {
    let mut rig = Rig::new(&["AAPL", "MSFT", "NVDA", "SPY"]);
    let ctx = rig.ctx.clone();
    rig.workspace.watchlist_pane.set_visible(false);
    rig.workspace.pick_preset(grid::PRESETS[3], &ctx);
    rig
}

#[test]
fn all_four_trading_panels_swap_combine_stack_undo_and_roundtrip_sqlite() {
    for kind in ALL_TRADING_PANELS {
        assert!(kind.is_offered(), "{kind:?} must be in PanelKind::OFFERED");
        let mut rig = four_chart_rig();
        let ctx = rig.ctx.clone();
        let ws = &mut rig.workspace;
        assert_eq!(ws.charts.len(), 4);

        // 1. Stack `kind` and a partner trading panel as tabs inside the bottom-left slot.
        let bottom_left = ws.columns[0].chart_ids()[1];
        let partner = if kind == PanelKind::Positions {
            PanelKind::Orders
        } else {
            PanelKind::Positions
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
        assert_eq!(
            stacked_slot.tabs.len(),
            3,
            "chart + {kind:?} + {partner:?} must stack as tabs inside one slot"
        );

        // 2. Replace single cell (top-right) with this trading panel & combine into 2-cell SlotSpan.
        let top_right = ws.columns[1].chart_ids()[0];
        ws.set_place_panel(top_right, kind.clone(), None, &ctx);
        let span_place = ws.columns[1].chart_ids()[0];
        assert!(
            ws.panels.slots.panels().any(|p| p.kind == kind),
            "{kind:?} must be placed in single cell"
        );
        ws.expand_place(span_place, SpanDirection::NextInColumn, &ctx);
        assert!(
            ws.slot_span_at(span_place).is_some_and(|s| s.is_combined()),
            "{kind:?} must support 2-cell combined SlotSpan"
        );

        // 3. SQLite / JSON layout round-trip preserves both stacked tabs and 2-cell SlotSpan.
        let persisted = ws.persisted_panels().expect("persisted panels");
        let json = serde_json::to_string(&persisted).unwrap();
        let restored: crate::model::panel::record::TabPanels = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, persisted);
        assert!(restored.slots.panels().any(|p| p.kind == kind));
        assert!(restored.slots.panels().any(|p| p.kind == partner));

        // 4. Undo unwinds 2-cell combine -> single-cell replacement cleanly.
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
fn link_group_market_participation_matches_trading_panel_roles() {
    assert!(PanelKind::Positions.has_market());
    assert!(PanelKind::Orders.has_market());
    assert!(PanelKind::Trades.has_market());
    assert!(!PanelKind::Balances.has_market());
}

#[test]
fn trading_desk_feed_privacy_mode_fails_closed_on_store_lock_contention() {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let mut feed = TradingDeskFeed::default();
    assert!(!feed.privacy_mode(&store, None, None));

    // Enabling privacy mode masks immediately.
    store
        .lock()
        .unwrap()
        .set_setting(PRIVACY_KEY, &true)
        .unwrap();
    assert!(feed.privacy_mode(&store, None, None));

    // Disabling privacy mode unmasks when lock is free, but fails CLOSED when contended!
    store
        .lock()
        .unwrap()
        .set_setting(PRIVACY_KEY, &false)
        .unwrap();
    assert!(!feed.privacy_mode(&store, None, None));

    let _guard = store.lock().unwrap();
    assert!(
        feed.privacy_mode(&store, None, None),
        "contended store mutex MUST fail closed to privacy_mode = true"
    );
}

#[test]
fn trading_desk_feed_caches_by_revision_without_per_frame_rebuild() {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let quotes = crate::service::watchlist_quotes::WatchlistQuoteBook::default();
    let ctx = eframe::egui::Context::default();
    let paper = seed_paper_snapshot();
    let mut feed = TradingDeskFeed::default();

    let snap1 = feed.build(&ctx, &store, Some((&paper, 42)), None, &quotes, 1_760_000_000_000, false);
    let snap2 = feed.build(&ctx, &store, Some((&paper, 42)), None, &quotes, 1_760_000_005_000, false);
    assert!(
        Arc::ptr_eq(&snap1, &snap2),
        "identical revisions must return the exact cached Arc without rebuilding"
    );

    let snap3 = feed.build(&ctx, &store, Some((&paper, 43)), None, &quotes, 1_760_000_010_000, false);
    assert!(
        !Arc::ptr_eq(&snap2, &snap3),
        "advancing paper revision must rebuild snapshot"
    );
}

#[test]
fn positions_sleep_censor_masks_both_pnl_and_stop_ratio_under_privacy_and_contention() {
    let mut rig = Rig::new(&["AAPL"]);
    let ctx = rig.ctx.clone();
    rig.workspace.add_panel(PanelKind::Positions, &ctx);
    let id = rig.workspace.panel_ids()[0];
    let panel = Panel::new(id, PanelKind::Positions);
    let view = crate::workspace::panel::view::open(
        &panel,
        &rig.workspace.store,
        &rig.workspace.watchlist,
    )
    .expect("positions view");

    let raw = Kept {
        rows: vec![vec!["AAPL".into(), "+$1,840.50".into(), "80/100.3".into()]],
        ..Kept::default()
    };

    // Privacy OFF -> stays unmasked.
    let mut unmasked = raw.clone();
    rig.workspace
        .with_shots(id, |shots| view.censor(&mut unmasked, shots));
    assert_eq!(unmasked.rows[0], ["AAPL", "+$1,840.50", "80/100.3"]);

    // Privacy ON -> masks BOTH col 1 (Unrealized) and col 2 (Stop ratio)!
    rig.workspace
        .store
        .lock()
        .unwrap()
        .set_setting(PRIVACY_KEY, &true)
        .unwrap();
    let mut masked = raw.clone();
    rig.workspace
        .with_shots(id, |shots| view.censor(&mut masked, shots));
    assert_eq!(masked.rows[0], ["AAPL", "••••", "••••"]);

    // Privacy OFF + contended store lock -> fails CLOSED and masks BOTH col 1 & col 2!
    rig.workspace
        .store
        .lock()
        .unwrap()
        .set_setting(PRIVACY_KEY, &false)
        .unwrap();
    let _held = rig.workspace.store.lock().unwrap();
    let mut contended = raw;
    rig.workspace
        .with_shots(id, |shots| view.censor(&mut contended, shots));
    assert_eq!(contended.rows[0], ["AAPL", "••••", "••••"]);
}

#[test]
fn ibkr_position_normalizes_results_in_own_base_and_ambiguous() {
    let quotes = crate::service::watchlist_quotes::WatchlistQuoteBook::default();
    let mut figs = Figures::default();
    figs.account
        .insert(("NetLiquidation".into(), "CAD".into()), "100000".into());
    figs.ledger
        .insert(("ExchangeRate".into(), "USD".into()), "1.40".into());
    let rates = IbkrRates::of(&figs);

    let contract = IbkrContract {
        id: ContractId {
            conid: 265598,
            exchange: "NASDAQ".into(),
            currency: "USD".into(),
            expiry: String::new(),
            multiplier: 1.0,
        },
        kind: IbkrAssetKind::Stock,
        symbol: "AAPL".into(),
        local_symbol: "AAPL".into(),
        listing_exchange: "NASDAQ".into(),
        strike: 0.0,
        right: None,
    };

    // Case 1: ResultsIn::Base — IBKR sent CAD figures for a USD stock (paid = 100 * 100 USD * 1.40 = 14,000 CAD,
    // value = 15,400 CAD, unrealized = +1,400 CAD).
    let mut base_pos = IbkrPosition::new(PositionNews {
        account: AccountId::new("U1"),
        contract: contract.clone(),
        quantity: 100.0,
        average_cost: 100.0,
    });
    base_pos.results = Some(Results {
        daily: Some(280.0),      // 280 CAD = 200 USD
        unrealized: Some(1_400.0), // 1400 CAD = 1000 USD
        realized: Some(140.0),   // 140 CAD = 100 USD
        value: Some(15_400.0),   // 15400 CAD = 11000 USD ($110/sh)
        quantity: Some(100.0),
    });
    let row_base = project_ibkr_position(&base_pos, Some(&rates), &quotes, &[]);
    // Native USD figures normalized by dividing by 1.40:
    assert!((row_base.unrealized_pnl.unwrap() - 1_000.0).abs() < 1e-6);
    assert!((row_base.market_value.unwrap() - 11_000.0).abs() < 1e-6);
    assert!((row_base.last_price.unwrap() - 110.0).abs() < 1e-6);
    // Base CAD display multiplies back by 1.40 ONCE -> exact 1,400 CAD (no double conversion!):
    let (cad_unr, cad_ccy) = row_base.display_money(row_base.unrealized_pnl, true);
    assert_eq!(cad_ccy, "CAD");
    assert!((cad_unr.unwrap() - 1_400.0).abs() < 1e-6);

    // Case 2: ResultsIn::Own — IBKR sent native USD figures (paid = 10,000 USD, value = 11,000 USD, unr = +1,000 USD).
    let mut own_pos = IbkrPosition::new(PositionNews {
        account: AccountId::new("U1"),
        contract: contract.clone(),
        quantity: 100.0,
        average_cost: 100.0,
    });
    own_pos.results = Some(Results {
        daily: Some(200.0),
        unrealized: Some(1_000.0),
        realized: None,
        value: Some(11_000.0),
        quantity: Some(100.0),
    });
    let row_own = project_ibkr_position(&own_pos, Some(&rates), &quotes, &[]);
    assert!((row_own.unrealized_pnl.unwrap() - 1_000.0).abs() < 1e-6);
    assert_eq!(row_own.realized_pnl, None, "unset IBKR realized P&L stays None");

    // Case 3: Ambiguous ResultsIn::None (no FX rate for foreign currency) -> leaves results None!
    let mut empty_figs = Figures::default();
    empty_figs
        .account
        .insert(("NetLiquidation".into(), "CAD".into()), "100000".into());
    let empty_rates = IbkrRates::of(&empty_figs);
    let row_ambig = project_ibkr_position(&base_pos, Some(&empty_rates), &quotes, &[]);
    assert_eq!(row_ambig.unrealized_pnl, None);
    assert_eq!(row_ambig.market_value, None);
}

#[test]
fn paper_option_quote_never_contaminates_underlying_stock_and_coinbase_venue_resolves() {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let quotes = crate::service::watchlist_quotes::WatchlistQuoteBook::default();
    quotes.apply(HashMap::from([
        (
            InstrumentId::new(DataSource::Yahoo, "AAPL").key(),
            WatchlistQuote {
                last: Some(232.40),
                change_percent: Some(1.2),
                ..Default::default()
            },
        ),
        (
            InstrumentId::new(DataSource::Ibkr, "AAPL260619C00240000").key(),
            WatchlistQuote {
                last: Some(3.20),
                ..Default::default()
            },
        ),
        (
            InstrumentId::new(DataSource::Coinbase, "BTC-USD").key(),
            WatchlistQuote {
                last: Some(95_000.0),
                change_percent: Some(2.5),
                ..Default::default()
            },
        ),
    ]));

    let mut paper = PaperTradingSnapshot::default();
    paper.accounts.push(PaperAccount::new(1, "Paper Main", 1_760_000_000_000));
    let aapl_opt = PaperInstrument::chart("AAPL260619C00240000", "AAPL 240C", DataSource::Ibkr);
    let aapl_stk = PaperInstrument::chart("AAPL", "Apple Inc.", DataSource::Yahoo);
    let btc_cb = PaperInstrument::chart("BTC-USD", "Bitcoin", DataSource::Coinbase);

    // Put the option position BEFORE the stock position so any underlying-key overwrite would hit AAPL!
    for (inst, qty, avg) in [(aapl_opt, 1.0, 3.00), (aapl_stk, 10.0, 220.0), (btc_cb, 0.25, 90_000.0)] {
        paper.positions.push(PaperPosition {
            account_id: 1,
            instrument: inst,
            signed_quantity: qty,
            average_entry_price: avg,
            realized_gross_pnl: 0.0,
            commissions: 0.0,
            opened_at: 1_760_000_000_000,
            updated_at: 1_760_000_000_000,
        });
    }

    let ctx = eframe::egui::Context::default();
    let mut feed = TradingDeskFeed::default();
    let snap = feed.build(&ctx, &store, Some((&paper, 1)), None, &quotes, 1_760_000_100_000, false);

    let aapl = snap.positions.iter().find(|p| p.symbol == "AAPL").unwrap();
    assert_eq!(
        aapl.last_price,
        Some(232.40),
        "AAPL stock mark must NOT be overwritten by AAPL option's $3.20 quote"
    );
    let opt = snap.positions.iter().find(|p| p.asset_kind.is_option()).unwrap();
    assert_eq!(opt.last_price, Some(3.20));

    let btc = snap.positions.iter().find(|p| p.symbol.contains("BTC")).unwrap();
    assert_eq!(
        btc.last_price,
        Some(95_000.0),
        "Coinbase paper position must resolve its exact venue quote from WatchlistQuoteBook"
    );
}

#[test]
fn ibkr_bracket_child_linked_by_order_id_attaches_to_parent_row() {
    let contract = IbkrContract {
        id: ContractId {
            conid: 265598,
            exchange: "NASDAQ".into(),
            currency: "USD".into(),
            expiry: String::new(),
            multiplier: 1.0,
        },
        kind: IbkrAssetKind::Stock,
        symbol: "AAPL".into(),
        local_symbol: "AAPL".into(),
        listing_exchange: "NASDAQ".into(),
        strike: 0.0,
        right: None,
    };
    let parent = IbkrOrder {
        news: OrderNews {
            account: AccountId::new("U1"),
            perm_id: 900_001,
            client_id: 4320,
            order_id: 77,
            contract: contract.clone(),
            side: Some(IbkrSide::Buy),
            quantity: 100.0,
            kind: "LMT".into(),
            limit: Some(230.0),
            tif: "GTC".into(),
            status: IbkrOrderStatus::Working,
            ..Default::default()
        },
        filled: 0.0,
        in_doubt: false,
        heard_ms: 1_760_000_000_000,
        origin: IbkrOrigin::LocalCharts,
    };
    // Child references parent via `order_id = 77` (not `perm_id = 900_001`), matching convert.rs!
    let child_sl = IbkrOrder {
        news: OrderNews {
            account: AccountId::new("U1"),
            perm_id: 900_002,
            client_id: 4320,
            order_id: 78,
            contract,
            side: Some(IbkrSide::Sell),
            quantity: 100.0,
            kind: "STP".into(),
            stop: Some(220.0),
            tif: "GTC".into(),
            parent: 77,
            status: IbkrOrderStatus::Working,
            ..Default::default()
        },
        filled: 0.0,
        in_doubt: false,
        heard_ms: 1_760_000_001_000,
        origin: IbkrOrigin::LocalCharts,
    };

    let ibkr_orders = [parent, child_sl];
    let index = IbkrOrderIdIndex::build(ibkr_orders.iter());
    let rows: Vec<_> = ibkr_orders
        .iter()
        .map(|o| project_ibkr_order(o, &index))
        .collect();
    assert_eq!(rows[0].id, "ibkr-perm-900001");
    assert_eq!(rows[1].parent_id.as_deref(), Some("ibkr-perm-900001"));

    let display = build_order_rows(
        &rows,
        &OrdersFilter {
            bucket: OrderBucket::Working,
            account: None,
            group_plans: true,
        },
        "",
    );
    assert_eq!(display.len(), 2);
    assert_eq!(display[0].indent, 0);
    assert_eq!(display[1].indent, 1);
    assert_eq!(display[1].bracket, PlanBracket::LastBranch);
}

fn seed_paper_snapshot() -> PaperTradingSnapshot {
    let now = 1_760_864_000_000;
    let mut snap = PaperTradingSnapshot::default();
    snap.accounts.push(PaperAccount::new(1, "Paper Main", now - 86_400_000));
    snap.selected_account_id = Some(1);

    let aapl = PaperInstrument::chart("AAPL", "Apple Inc.", DataSource::Yahoo);
    let nvda = PaperInstrument::chart("NVDA", "NVIDIA Corp.", DataSource::Yahoo);
    let msft = PaperInstrument::chart("MSFT", "Microsoft Corp.", DataSource::Yahoo);

    for (inst, px) in [(&aapl, 232.40), (&nvda, 138.20), (&msft, 424.60)] {
        snap.quotes.insert(
            inst.key.clone(),
            PaperQuote {
                instrument_key: inst.key.clone(),
                bid: Some(px - 0.05),
                ask: Some(px + 0.05),
                last: Some(px),
                timestamp: now,
                is_market_open: true,
            },
        );
    }

    snap.positions.push(PaperPosition {
        account_id: 1,
        instrument: aapl.clone(),
        signed_quantity: 100.0,
        average_entry_price: 218.50,
        realized_gross_pnl: 420.0,
        commissions: 2.0,
        opened_at: now - 10_000_000,
        updated_at: now,
    });
    snap.positions.push(PaperPosition {
        account_id: 1,
        instrument: nvda.clone(),
        signed_quantity: 50.0,
        average_entry_price: 141.00,
        realized_gross_pnl: 0.0,
        commissions: 1.0,
        opened_at: now - 5_000_000,
        updated_at: now,
    });

    // Entry + paired TP1 / SL1
    snap.orders.push(PaperOrder {
        id: 100,
        account_id: 1,
        instrument: aapl.clone(),
        side: PaperOrderSide::Buy,
        kind: PaperOrderType::Limit,
        original_quantity: 100.0,
        filled_quantity: 100.0,
        average_fill_price: Some(218.50),
        limit_price: Some(218.50),
        stop_price: None,
        time_in_force: PaperTimeInForce::GoodTilCanceled,
        status: PaperOrderStatus::Filled,
        role: PaperOrderRole::Entry,
        parent_order_id: None,
        take_profit: Some(245.0),
        stop_loss: Some(210.0),
        oco_group_id: None,
        stop_triggered: false,
        reserved_margin: 0.0,
        rejection_reason: None,
        created_at: now - 10_000_000,
        updated_at: now - 10_000_000,
    });
    snap.orders.push(PaperOrder {
        id: 101,
        account_id: 1,
        instrument: aapl.clone(),
        side: PaperOrderSide::Sell,
        kind: PaperOrderType::Limit,
        original_quantity: 80.0,
        filled_quantity: 0.0,
        average_fill_price: None,
        limit_price: Some(245.00),
        stop_price: None,
        time_in_force: PaperTimeInForce::GoodTilCanceled,
        status: PaperOrderStatus::Working,
        role: PaperOrderRole::TakeProfit,
        parent_order_id: Some(100),
        take_profit: None,
        stop_loss: None,
        oco_group_id: Some(501),
        stop_triggered: false,
        reserved_margin: 0.0,
        rejection_reason: None,
        created_at: now - 9_900_000,
        updated_at: now - 9_900_000,
    });
    snap.orders.push(PaperOrder {
        id: 102,
        account_id: 1,
        instrument: aapl.clone(),
        side: PaperOrderSide::Sell,
        kind: PaperOrderType::Stop,
        original_quantity: 80.0,
        filled_quantity: 0.0,
        average_fill_price: None,
        limit_price: None,
        stop_price: Some(210.00),
        time_in_force: PaperTimeInForce::GoodTilCanceled,
        status: PaperOrderStatus::Working,
        role: PaperOrderRole::StopLoss,
        parent_order_id: Some(100),
        take_profit: None,
        stop_loss: None,
        oco_group_id: Some(501),
        stop_triggered: false,
        reserved_margin: 0.0,
        rejection_reason: None,
        created_at: now - 9_900_000,
        updated_at: now - 9_900_000,
    });

    snap.orders.push(PaperOrder {
        id: 105,
        account_id: 1,
        instrument: msft.clone(),
        side: PaperOrderSide::Sell,
        kind: PaperOrderType::Limit,
        original_quantity: 25.0,
        filled_quantity: 25.0,
        average_fill_price: Some(424.60),
        limit_price: Some(424.60),
        stop_price: None,
        time_in_force: PaperTimeInForce::Day,
        status: PaperOrderStatus::Filled,
        role: PaperOrderRole::Entry,
        parent_order_id: None,
        take_profit: None,
        stop_loss: None,
        oco_group_id: None,
        stop_triggered: false,
        reserved_margin: 0.0,
        rejection_reason: None,
        created_at: now - 2_000_000,
        updated_at: now - 2_000_000,
    });
    snap.fills.push(PaperFill {
        id: 200,
        order_id: 100,
        account_id: 1,
        instrument: aapl,
        side: PaperOrderSide::Buy,
        quantity: 100.0,
        price: 218.50,
        commission: 1.00,
        price_source: PaperFillPriceSource::BidAsk,
        timestamp: now - 10_000_000,
    });
    snap.fills.push(PaperFill {
        id: 201,
        order_id: 105,
        account_id: 1,
        instrument: msft,
        side: PaperOrderSide::Sell,
        quantity: 25.0,
        price: 424.60,
        commission: 1.00,
        price_source: PaperFillPriceSource::BidAsk,
        timestamp: now - 2_000_000,
    });

    snap
}

/// Offscreen live multi-panel workspace grid screenshot (Chart + Positions + Orders/Trades stacked
/// + Balances in a 2×2 grid, Dark & Light):
/// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib workspace::panel::trading_tests::gallery_live_trading_workspace_grid -- --ignored`
#[test]
#[ignore = "writes images for a person to look at"]
fn gallery_live_trading_workspace_grid() {
    if gallery_dir().is_none() {
        return;
    }
    let _guard = theme::RestoreDefaultTheme;

    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let mut rig = four_chart_rig();
        let ctx = rig.ctx.clone();

        // Populate Paper Trading store so all 4 grid panels render rich live data.
        let seeded = seed_paper_snapshot();
        assert!(
            seeded.integrity_issues().is_empty(),
            "seeded paper snapshot integrity issues: {:?}",
            seeded.integrity_issues()
        );
        rig.workspace
            .store
            .lock()
            .unwrap()
            .save_paper_trading(&seeded)
            .unwrap();
        let paper = Arc::new(Mutex::new(crate::host::paper::PaperHost::load(
            rig.workspace.store.clone(),
        )));
        assert!(!paper.lock().unwrap().snapshot().accounts.is_empty());

        // Top-left: AAPL Chart; Bottom-left: Positions; Top-right: Orders stacked with Trades;
        // Bottom-right: Balances.
        let bottom_left = rig.workspace.columns[0].chart_ids()[1];
        let top_right = rig.workspace.columns[1].chart_ids()[0];
        let bottom_right = rig.workspace.columns[1].chart_ids()[1];

        rig.workspace
            .set_place_panel(bottom_left, PanelKind::Positions, None, &ctx);
        rig.workspace.change_slots(
            SlotChange::Stack {
                place: top_right,
                kind: PanelKind::Orders,
            },
            &ctx,
        );
        let ord_place = rig.workspace.columns[1].chart_ids()[0];
        rig.workspace.change_slots(
            SlotChange::Stack {
                place: ord_place,
                kind: PanelKind::Trades,
            },
            &ctx,
        );
        // Bring Orders to front of top-right stack so both tabs (Orders | Trades) show in bar.
        if let Some(slot) = rig.workspace.panels.slots.slot(ord_place)
            && let Some(ord_tab) = slot.tabs.iter().find(|t| {
                matches!(
                    t,
                    crate::model::panel::slot::Content::Panel(p) if p.kind == PanelKind::Orders
                )
            })
        {
            let ord_id = ord_tab.id();
            rig.workspace.panels.slots.bring_forward(ord_id);
        }
        rig.workspace
            .set_place_panel(bottom_right, PanelKind::Balances, None, &ctx);

        let mut screen = Screen::new(vec2(1440.0, 860.0));
        theme::apply(&screen.ctx, app_theme);
        let mut last = None;
        for _ in 0..4 {
            last = Some(screen.run(Vec::new(), |ui| {
                let _ = rig.workspace.ui(ui, &paper);
            }));
        }
        screen.save(&format!("trading-workspace-grid-{theme_name}"), last.unwrap());
    }
}
