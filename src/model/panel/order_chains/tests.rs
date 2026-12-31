use super::grouping::classify_strategy;
use super::*;
use crate::model::paper::{
    PaperAccount, PaperFill, PaperInstrument, PaperOrderSide, PaperPosition, PaperQuote,
    PaperTradingSnapshot,
};
use local_charts_market_core::DataSource;
use std::collections::HashMap;

const BASE_TS: i64 = 1_760_000_000_000; // Oct 2025

fn opt_exec(
    id: &str,
    underlying: &str,
    key: &str,
    expiry_day: i64,
    strike: f64,
    is_call: bool,
    side: TradeSide,
    qty: f64,
    price: f64,
    ts: i64,
    group: Option<&str>,
) -> RawExecution {
    RawExecution {
        id: id.to_owned(),
        origin: ChainOrigin::Paper,
        account: "Paper".to_owned(),
        underlying: underlying.to_owned(),
        instrument_key: key.to_owned(),
        display_symbol: format!(
            "{underlying} {strike:.0}{}",
            if is_call { "C" } else { "P" }
        ),
        asset: AssetType::Option {
            expiry_day: Some(expiry_day),
            strike,
            is_call,
        },
        multiplier: 100.0,
        side,
        quantity: qty,
        price,
        commission: 0.0,
        realized_pnl: None,
        timestamp_ms: ts,
        order_group_key: group.map(str::to_owned),
    }
}

#[test]
fn rolled_short_put_chain_tracks_cumulative_credit_realized_and_unrealized_pnl() {
    let exp1 = BASE_TS / DAY_MS + 30;
    let exp2 = BASE_TS / DAY_MS + 60;
    let execs = vec![
        // Open: STO 1 AAPL 200P @ 3.00 (+$300)
        opt_exec(
            "1",
            "AAPL",
            "AAPL_200P_1",
            exp1,
            200.0,
            false,
            TradeSide::Sell,
            1.0,
            3.00,
            BASE_TS,
            Some("ord-1"),
        ),
        // Roll: BTC 1 AAPL 200P @ 2.00 (-$200) + STO 1 AAPL 195P @ 3.50 (+$350)
        opt_exec(
            "2",
            "AAPL",
            "AAPL_200P_1",
            exp1,
            200.0,
            false,
            TradeSide::Buy,
            1.0,
            2.00,
            BASE_TS + 5 * DAY_MS,
            Some("ord-2"),
        ),
        opt_exec(
            "3",
            "AAPL",
            "AAPL_195P_2",
            exp2,
            195.0,
            false,
            TradeSide::Sell,
            1.0,
            3.50,
            BASE_TS + 5 * DAY_MS,
            Some("ord-2"),
        ),
    ];
    let mut marks = HashMap::new();
    marks.insert("AAPL_195P_2".to_owned(), 2.50);

    let snap = build_snapshot(&execs, &[], &marks, BASE_TS + 10 * DAY_MS, true, false);
    assert_eq!(snap.chains.len(), 1);
    let chain = &snap.chains[0];
    assert_eq!(chain.status, ChainStatus::Open);
    assert_eq!(chain.strategy, StrategyKind::ShortPut);
    assert_eq!(chain.roll_count, 1);
    assert_eq!(chain.events.len(), 2);
    assert!(chain.events[1].is_roll);
    assert_eq!(chain.events[1].legs[0].action, ChainAction::Btc);
    assert_eq!(chain.events[1].legs[1].action, ChainAction::Sto);
    // Cumulative credit across the roll: +3.00 - 2.00 + 3.50 = +4.50 Cr
    assert!((chain.avg_trade_price - 4.50).abs() < 1e-6);
    assert!((chain.realized_pnl - 100.0).abs() < 1e-6);
    assert!((chain.unrealized_pnl - 100.0).abs() < 1e-6);
    assert!((chain.total_pnl - 200.0).abs() < 1e-6);
    assert_eq!(chain.open_legs.len(), 1);
    assert_eq!(chain.open_legs[0].dte, Some(50));
}

#[test]
fn closing_and_reopening_same_underlying_creates_two_distinct_chains() {
    let exp = BASE_TS / DAY_MS + 45;
    let execs = vec![
        // Chain 1: Vertical spread opened & closed for profit
        opt_exec(
            "1",
            "SPY",
            "SPY_550P",
            exp,
            550.0,
            false,
            TradeSide::Sell,
            1.0,
            4.00,
            BASE_TS,
            Some("o1"),
        ),
        opt_exec(
            "2",
            "SPY",
            "SPY_545P",
            exp,
            545.0,
            false,
            TradeSide::Buy,
            1.0,
            2.20,
            BASE_TS,
            Some("o1"),
        ),
        opt_exec(
            "3",
            "SPY",
            "SPY_550P",
            exp,
            550.0,
            false,
            TradeSide::Buy,
            1.0,
            1.50,
            BASE_TS + 2 * DAY_MS,
            Some("o2"),
        ),
        opt_exec(
            "4",
            "SPY",
            "SPY_545P",
            exp,
            545.0,
            false,
            TradeSide::Sell,
            1.0,
            0.70,
            BASE_TS + 2 * DAY_MS,
            Some("o2"),
        ),
        // Chain 2: Fresh Strangle opened 5 days later
        opt_exec(
            "5",
            "SPY",
            "SPY_580C",
            exp,
            580.0,
            true,
            TradeSide::Sell,
            1.0,
            1.80,
            BASE_TS + 7 * DAY_MS,
            Some("o3"),
        ),
        opt_exec(
            "6",
            "SPY",
            "SPY_530P",
            exp,
            530.0,
            false,
            TradeSide::Sell,
            1.0,
            1.70,
            BASE_TS + 7 * DAY_MS,
            Some("o3"),
        ),
    ];
    let mut marks = HashMap::new();
    marks.insert("SPY_580C".to_owned(), 2.20);
    marks.insert("SPY_530P".to_owned(), 1.90);

    let snap = build_snapshot(&execs, &[], &marks, BASE_TS + 10 * DAY_MS, true, false);
    assert_eq!(snap.chains.len(), 2);
    // Open chain sorts first.
    assert_eq!(snap.chains[0].status, ChainStatus::Open);
    assert_eq!(snap.chains[0].strategy, StrategyKind::Strangle);
    assert!((snap.chains[0].total_pnl - (-60.0)).abs() < 1e-6);

    assert_eq!(snap.chains[1].status, ChainStatus::Closed);
    assert_eq!(snap.chains[1].strategy, StrategyKind::Vertical);
    // Opened at +1.80 Cr, closed at -0.80 Db => +$100 realized.
    assert!((snap.chains[1].total_pnl - 100.0).abs() < 1e-6);
    assert!(snap.chains[1].open_legs.is_empty());
}

#[test]
fn classifies_iron_condor_calendar_and_stock_plus_calls() {
    let e1 = Some(20_500);
    let e2 = Some(20_530);
    assert_eq!(
        classify_strategy(&[
            (AssetType::Option { expiry_day: e1, strike: 500.0, is_call: false }, 1.0),
            (AssetType::Option { expiry_day: e1, strike: 510.0, is_call: false }, -1.0),
            (AssetType::Option { expiry_day: e1, strike: 550.0, is_call: true }, -1.0),
            (AssetType::Option { expiry_day: e1, strike: 560.0, is_call: true }, 1.0),
        ]),
        StrategyKind::IronCondor
    );
    assert_eq!(
        classify_strategy(&[
            (AssetType::Option { expiry_day: e1, strike: 520.0, is_call: true }, -1.0),
            (AssetType::Option { expiry_day: e2, strike: 520.0, is_call: true }, 1.0),
        ]),
        StrategyKind::Calendar
    );
    assert_eq!(
        classify_strategy(&[
            (AssetType::Stock, 100.0),
            (AssetType::Option { expiry_day: e1, strike: 220.0, is_call: true }, -1.0),
        ]),
        StrategyKind::StockAndCalls
    );
}

#[test]
fn filters_by_gain_loss_open_closed_timeframe_and_linked_underlying() {
    let now = BASE_TS + 100 * DAY_MS;
    let exp = now / DAY_MS + 20;
    let execs = vec![
        // Old closed winner (90 days ago)
        opt_exec("1", "AAPL", "A1", exp, 200.0, false, TradeSide::Sell, 1.0, 2.0, now - 95 * DAY_MS, Some("a")),
        opt_exec("2", "AAPL", "A1", exp, 200.0, false, TradeSide::Buy, 1.0, 1.0, now - 90 * DAY_MS, Some("b")),
        // Recent open loser (5 days ago)
        opt_exec("3", "NVDA", "N1", exp, 130.0, true, TradeSide::Buy, 1.0, 5.0, now - 5 * DAY_MS, Some("c")),
    ];
    let mut marks = HashMap::new();
    marks.insert("N1".to_owned(), 3.0);
    let snap = build_snapshot(&execs, &[], &marks, now, true, false);
    assert_eq!(snap.chains.len(), 2);

    // Gain only
    let gain_only = ChainFilter { loss: false, ..Default::default() };
    assert_eq!(snap.filtered(&gain_only, now, "", None).len(), 1);
    assert_eq!(snap.filtered(&gain_only, now, "", None)[0].underlying, "AAPL");

    // 30d timeframe excludes 90d-old AAPL chain
    let d30 = ChainFilter { timeframe: ChainTimeframe::Days30, ..Default::default() };
    let recent = snap.filtered(&d30, now, "", None);
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].underlying, "NVDA");

    // Follow linked underlying
    let linked = ChainFilter { follow_linked: true, ..Default::default() };
    let only_aapl = snap.filtered(&linked, now, "", Some("AAPL"));
    assert_eq!(only_aapl.len(), 1);
    assert_eq!(only_aapl[0].underlying, "AAPL");
}

#[test]
fn paper_snapshot_extracts_occ_options_and_masks_privacy_money() {
    let mut snap = PaperTradingSnapshot::default();
    snap.accounts.push(PaperAccount::new(1, "Paper Main", BASE_TS));
    let call = PaperInstrument::chart("AAPL260619C00220000", "AAPL 220C", DataSource::Ibkr);
    snap.fills.push(PaperFill {
        id: 1,
        order_id: 10,
        account_id: 1,
        instrument: call.clone(),
        side: PaperOrderSide::Sell,
        quantity: 2.0,
        price: 4.25,
        commission: 1.30,
        price_source: Default::default(),
        timestamp: BASE_TS,
    });
    snap.positions.push(PaperPosition {
        account_id: 1,
        instrument: call.clone(),
        signed_quantity: -2.0,
        average_entry_price: 4.25,
        realized_gross_pnl: 0.0,
        commissions: 1.30,
        opened_at: BASE_TS,
        updated_at: BASE_TS,
    });
    snap.quotes.insert(
        call.key.clone(),
        PaperQuote {
            instrument_key: call.key.clone(),
            bid: Some(3.10),
            ask: Some(3.30),
            last: Some(3.20),
            timestamp: BASE_TS + 1_000,
            is_market_open: true,
        },
    );

    let (execs, positions, marks) = paper::extract_paper_inputs(&snap);
    let built = build_snapshot(&execs, &positions, &marks, BASE_TS + DAY_MS, true, false);
    assert_eq!(built.chains.len(), 1);
    let chain = &built.chains[0];
    assert_eq!(chain.underlying, "AAPL");
    assert_eq!(chain.strategy, StrategyKind::ShortCall);
    // Sold 2 @ 4.25 (+850 - 1.30 = 848.70), mark mid 3.20 (-640) => +208.70 P&L
    assert!((chain.total_pnl - 208.70).abs() < 1e-4);

    assert_eq!(format_signed_money(208.70, true), PRIVACY_MASK);
    assert_eq!(format_money(850.0, true), PRIVACY_MASK);
    assert_eq!(format_trade_price(4.25, true), PRIVACY_MASK);
    assert_eq!(format_mark_price(Some(-3.20), true), PRIVACY_MASK);
}

#[test]
fn ignores_non_finite_and_negative_inputs_and_handles_fractional_crypto_qty() {
    let bad_execs = vec![
        RawExecution {
            id: "nan-qty".into(),
            origin: ChainOrigin::Paper,
            account: "Paper".into(),
            underlying: "BTCUSDT".into(),
            instrument_key: "Binance:BTCUSDT".into(),
            display_symbol: "BTCUSDT".into(),
            asset: AssetType::Crypto,
            multiplier: 1.0,
            side: TradeSide::Buy,
            quantity: f64::NAN,
            price: 60_000.0,
            commission: 0.0,
            realized_pnl: None,
            timestamp_ms: BASE_TS,
            order_group_key: None,
        },
        RawExecution {
            id: "neg-qty".into(),
            origin: ChainOrigin::Paper,
            account: "Paper".into(),
            underlying: "BTCUSDT".into(),
            instrument_key: "Binance:BTCUSDT".into(),
            display_symbol: "BTCUSDT".into(),
            asset: AssetType::Crypto,
            multiplier: 1.0,
            side: TradeSide::Buy,
            quantity: -1.0,
            price: 60_000.0,
            commission: 0.0,
            realized_pnl: None,
            timestamp_ms: BASE_TS,
            order_group_key: None,
        },
        RawExecution {
            id: "inf-mult".into(),
            origin: ChainOrigin::Paper,
            account: "Paper".into(),
            underlying: "BTCUSDT".into(),
            instrument_key: "Binance:BTCUSDT".into(),
            display_symbol: "BTCUSDT".into(),
            asset: AssetType::Crypto,
            multiplier: f64::INFINITY,
            side: TradeSide::Buy,
            quantity: 0.25,
            price: 60_000.0,
            commission: 0.0,
            realized_pnl: None,
            timestamp_ms: BASE_TS,
            order_group_key: None,
        },
        RawExecution {
            id: "valid-frac".into(),
            origin: ChainOrigin::Paper,
            account: "Paper".into(),
            underlying: "BTCUSDT".into(),
            instrument_key: "Binance:BTCUSDT".into(),
            display_symbol: "BTCUSDT".into(),
            asset: AssetType::Crypto,
            multiplier: 1.0,
            side: TradeSide::Buy,
            quantity: 0.25,
            price: 60_000.0,
            commission: 0.0,
            realized_pnl: None,
            timestamp_ms: BASE_TS + 1_000,
            order_group_key: Some("btc-1".into()),
        },
    ];
    let mut marks = HashMap::new();
    marks.insert("Binance:BTCUSDT".into(), 64_000.0);

    let snap = build_snapshot(&bad_execs, &[], &marks, BASE_TS + DAY_MS, true, false);
    assert_eq!(snap.chains.len(), 1);
    let chain = &snap.chains[0];
    // Fractional 0.25 BTC @ 60,000 -> avg_trade_price must be -60,000 (not clamped to 1.0 qty = -15,000).
    assert!((chain.avg_trade_price - (-60_000.0)).abs() < 1e-4);
    assert!((chain.mark_price.unwrap() - 64_000.0).abs() < 1e-4);
    assert!((chain.total_pnl - 1_000.0).abs() < 1e-4);

    assert_eq!(format_signed_money(f64::NAN, false), "—");
    assert_eq!(format_money(f64::INFINITY, false), "—");
    assert_eq!(format_trade_price(f64::NEG_INFINITY, false), "—");
    assert_eq!(format_qty(f64::NAN), "—");
    assert_eq!(format_signed_qty(f64::INFINITY), "—");
    assert_eq!(format_trade_price(-60_000.0, false), "$60,000.00 Db");
}
