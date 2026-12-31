use super::balances::{
    AccountBalances, BalanceMoney, CushionHealth, compute_cushion_pct, cushion_health,
    normalize_cushion_pct,
};
use super::orders::{
    OrderBucket, OrderRoleKind, OrderRow, OrderSide, OrderStatusKind, OrdersFilter, PlanBracket,
    build_order_rows, count_buckets,
};
use super::paper::{MarketQuoteMarks, project_paper};
use super::positions::{
    PositionAssetKind, PositionDisplayRow, PositionRow, PositionSortCol, PositionsFilter,
    PositionsSummary, build_display_rows, page_bounds,
};
use super::protection::{ProtectionOrderInput, ProtectionState, evaluate_protection};
use super::trades::{
    TradeActionKind, TradeListItem, TradePeriod, TradeRow, TradesFilter, build_trades_list,
};
use super::{
    DAY_MS, MISSING, PRIVACY_MASK, TradingOrigin, format_fx_rate, format_money, format_money_ccy,
    format_percent, format_price, format_qty, format_signed_money, format_signed_money_ccy,
    format_signed_qty, format_unsigned_percent, mask_account, redact_sensitive_text,
};
use crate::model::paper::{
    PaperAccount, PaperInstrument, PaperOrder, PaperOrderRole, PaperOrderSide, PaperOrderStatus,
    PaperOrderType, PaperPosition, PaperQuote, PaperTimeInForce, PaperTradingSnapshot,
};
use local_charts_market_core::DataSource;
use std::collections::{BTreeSet, HashMap};

// MARK: Formatters, NaN/Inf Validation & Privacy Mode

#[test]
fn formatters_enforce_minus_before_currency_nan_inf_and_zero_percent_rules() {
    // Minus strictly before currency symbol.
    assert_eq!(format_money(Some(-12.50), false), "-$12.50");
    assert_eq!(format_signed_money(Some(-12.50), false), "-$12.50");
    assert_eq!(format_signed_money(Some(1420.5), false), "+$1,420.50");
    assert_eq!(format_signed_money(Some(0.001), false), "$0.00");
    assert_eq!(format_signed_money(Some(-0.001), false), "$0.00");
    assert_eq!(format_money_ccy(Some(-12.50), "EUR", false), "-€12.50 EUR");
    assert_eq!(format_money_ccy(Some(-142.50), "CAD", false), "-142.50 CAD");
    assert_eq!(
        format_signed_money_ccy(Some(920.0), "CAD", false),
        "+920.00 CAD"
    );

    // Unset / NaN / Inf never fake $0.
    assert_eq!(format_signed_money(None, false), MISSING);
    assert_eq!(format_signed_money(Some(f64::NAN), false), MISSING);
    assert_eq!(format_signed_money(Some(f64::INFINITY), false), MISSING);
    assert_eq!(format_signed_money(Some(f64::NEG_INFINITY), false), MISSING);
    assert_eq!(format_money(None, false), MISSING);
    assert_eq!(format_money(Some(f64::NAN), false), MISSING);

    // Percentages: 0.0% for |v| < 0.05 (never -0.0%), — on NaN/Inf.
    assert_eq!(format_percent(Some(0.0)), "0.0%");
    assert_eq!(format_percent(Some(-0.049)), "0.0%");
    assert_eq!(format_percent(Some(0.049)), "0.0%");
    assert_eq!(format_percent(Some(1.84)), "+1.8%");
    assert_eq!(format_percent(Some(-2.46)), "-2.5%");
    assert_eq!(format_percent(Some(f64::NAN)), MISSING);
    assert_eq!(format_percent(Some(f64::INFINITY)), MISSING);
    assert_eq!(format_unsigned_percent(Some(-0.01)), "0.0%");
    assert_eq!(format_unsigned_percent(Some(85.24)), "85.2%");

    // Prices & quantities reject NaN/Inf and negative prices unless allowed.
    assert_eq!(format_price(Some(-5.0), false), MISSING);
    assert_eq!(format_price(Some(-1.20), true), "-1.20");
    assert_eq!(format_price(Some(f64::NAN), false), MISSING);
    assert_eq!(format_qty(100.3), "100.3");
    assert_eq!(format_qty(f64::INFINITY), MISSING);
    assert_eq!(format_fx_rate(Some(0.0)), MISSING);
    assert_eq!(format_fx_rate(Some(-1.2)), MISSING);
    assert_eq!(format_fx_rate(Some(1.3842)), "1.3842");

    // Privacy Mode masks every money figure, quantity, and account name to ••••.
    assert_eq!(format_money(Some(142_810.0), true), PRIVACY_MASK);
    assert_eq!(format_signed_money(Some(-12.50), true), PRIVACY_MASK);
    assert_eq!(format_signed_money(None, true), PRIVACY_MASK);
    assert_eq!(format_signed_qty(100.3, true), PRIVACY_MASK);
    assert_eq!(
        mask_account("U1234567", TradingOrigin::Ibkr, true),
        "IBKR ••••"
    );
    assert_eq!(
        redact_sensitive_text("Insufficient margin $12,400 on U1234567", true),
        "Insufficient margin •••• on ••••"
    );
    assert_eq!(
        redact_sensitive_text("Insufficient margin $12,400 on U1234567", false),
        "Insufficient margin $12,400 on U1234567"
    );
}

// MARK: Protection Keeper

fn stop_input(qty: f64, outside_rth: bool, oca: Option<&str>) -> ProtectionOrderInput {
    ProtectionOrderInput {
        origin: TradingOrigin::Ibkr,
        account_id: "ibkr:U1".into(),
        instrument_key: "ibkr:AAPL".into(),
        side: OrderSide::Sell,
        remaining_qty: qty,
        is_protective_stop: true,
        is_closing_exit: true,
        outside_rth,
        pending_cancel: false,
        oca_group: oca.map(str::to_owned),
    }
}

fn tp_input(qty: f64, oca: Option<&str>) -> ProtectionOrderInput {
    ProtectionOrderInput {
        origin: TradingOrigin::Ibkr,
        account_id: "ibkr:U1".into(),
        instrument_key: "ibkr:AAPL".into(),
        side: OrderSide::Sell,
        remaining_qty: qty,
        is_protective_stop: false,
        is_closing_exit: true,
        outside_rth: true,
        pending_cancel: false,
        oca_group: oca.map(str::to_owned),
    }
}

#[test]
fn protection_keeper_classifies_full_partial_none_rth_over_allocated_and_nan() {
    // 1. No stop
    let none = evaluate_protection(TradingOrigin::Ibkr, "ibkr:U1", "ibkr:AAPL", 100.0, &[]);
    assert_eq!(none.state, ProtectionState::NoStop);
    assert_eq!(none.ratio_text(), "0/100");

    // 2. Partial (80/100)
    let partial = evaluate_protection(
        TradingOrigin::Ibkr,
        "ibkr:U1",
        "ibkr:AAPL",
        100.0,
        &[stop_input(80.0, true, None)],
    );
    assert_eq!(partial.state, ProtectionState::Partial);
    assert_eq!(partial.ratio_text(), "80/100");

    // 3. Full Protected with OCA-paired TP + SL (50/50 + 50/50 = 100 covered, NOT over-allocated!)
    let oca_full = evaluate_protection(
        TradingOrigin::Ibkr,
        "ibkr:U1",
        "ibkr:AAPL",
        100.0,
        &[
            tp_input(50.0, Some("oca-1")),
            stop_input(50.0, true, Some("oca-1")),
            tp_input(50.0, Some("oca-2")),
            stop_input(50.0, true, Some("oca-2")),
        ],
    );
    assert_eq!(oca_full.state, ProtectionState::Protected);
    assert_eq!(oca_full.ratio_text(), "100/100");
    assert!(!oca_full.rth_only);

    // 4. RTH only (covered 100/100, outside_rth == false)
    let rth = evaluate_protection(
        TradingOrigin::Ibkr,
        "ibkr:U1",
        "ibkr:AAPL",
        100.0,
        &[stop_input(100.0, false, None)],
    );
    assert_eq!(rth.state, ProtectionState::RthOnly);
    assert!(rth.rth_only);
    assert_eq!(rth.ratio_text(), "100/100");

    // 5. Over-allocated (120 > 100 held — short-flip risk!)
    let over = evaluate_protection(
        TradingOrigin::Ibkr,
        "ibkr:U1",
        "ibkr:AAPL",
        100.0,
        &[stop_input(70.0, true, None), stop_input(50.0, true, None)],
    );
    assert_eq!(over.state, ProtectionState::OverAllocated);
    assert_eq!(over.ratio_text(), "120/100!");

    // 6. PendingCancel stop leaves position unprotected
    let mut cancelling = stop_input(100.0, true, None);
    cancelling.pending_cancel = true;
    let pc = evaluate_protection(
        TradingOrigin::Ibkr,
        "ibkr:U1",
        "ibkr:AAPL",
        100.0,
        &[cancelling],
    );
    assert_eq!(pc.state, ProtectionState::NoStop);
    assert!(pc.pending_cancel);

    // 7. Short position requires BUY-side protective stop
    let mut buy_stop = stop_input(50.0, true, None);
    buy_stop.side = OrderSide::Buy;
    let short_prot = evaluate_protection(
        TradingOrigin::Ibkr,
        "ibkr:U1",
        "ibkr:AAPL",
        -50.0,
        &[buy_stop],
    );
    assert_eq!(short_prot.state, ProtectionState::Protected);
    assert_eq!(short_prot.ratio_text(), "50/50");

    // 8. NaN / Inf quantities handled safely
    let nan_pos = evaluate_protection(
        TradingOrigin::Ibkr,
        "ibkr:U1",
        "ibkr:AAPL",
        f64::NAN,
        &[stop_input(f64::INFINITY, true, None)],
    );
    assert_eq!(nan_pos.ratio_text(), MISSING);
}

// MARK: Positions Grouping, Currency & Pagination

fn sample_position(id: &str, sym: &str, und: &str, kind: PositionAssetKind, unr: f64) -> PositionRow {
    PositionRow {
        id: id.into(),
        origin: TradingOrigin::Ibkr,
        account_id: "ibkr:U1".into(),
        account_label: "U1".into(),
        underlying: und.into(),
        instrument_key: id.into(),
        symbol: sym.into(),
        display_name: sym.into(),
        exchange: "NASDAQ".into(),
        asset_kind: kind,
        currency: "CAD".into(),
        base_currency: "USD".into(),
        fx_rate_to_base: Some(0.72),
        signed_qty: 100.0,
        multiplier: 1.0,
        avg_price: 100.0,
        last_price: Some(110.0),
        change_pct: Some(1.5),
        daily_pnl: Some(150.0),
        unrealized_pnl: Some(unr),
        unrealized_pct: Some(10.0),
        realized_pnl: None,
        market_value: Some(11_000.0),
        cost_basis: Some(10_000.0),
        is_delayed: false,
        is_canadian: false,
        protection: evaluate_protection(TradingOrigin::Ibkr, "ibkr:U1", id, 100.0, &[]),
    }
}

#[test]
fn positions_group_options_convert_base_ccy_and_paginate_after_sorting() {
    let rows = vec![
        sample_position("1", "AAPL", "AAPL", PositionAssetKind::Stock, 1200.0),
        sample_position("2", "AAPL 20Jun 240C", "AAPL", PositionAssetKind::Option, 300.0),
        sample_position("3", "NVDA 20Jun 150P", "NVDA", PositionAssetKind::Option, -100.0),
    ];

    // Native vs Base CCY conversion
    assert_eq!(rows[0].display_money(Some(1000.0), false), (Some(1000.0), "CAD"));
    assert_eq!(rows[0].display_money(Some(1000.0), true), (Some(720.0), "USD"));

    // Group options places AAPL option under AAPL stock, and emits synthetic header for NVDA.
    let filter = PositionsFilter {
        group_options: true,
        sort_col: PositionSortCol::UnrealizedPnl,
        sort_asc: false,
        ..PositionsFilter::default()
    };
    let display = build_display_rows(&rows, &filter, "");
    assert_eq!(display.len(), 4);
    assert!(matches!(
        &display[0],
        PositionDisplayRow::Position { row, indent: 0 } if row.symbol == "AAPL"
    ));
    assert!(matches!(
        &display[1],
        PositionDisplayRow::Position { row, indent: 1 } if row.symbol == "AAPL 20Jun 240C"
    ));
    assert!(matches!(
        &display[2],
        PositionDisplayRow::GroupHeader { underlying, option_count: 1, .. } if underlying == "NVDA"
    ));
    assert!(matches!(
        &display[3],
        PositionDisplayRow::Position { row, indent: 1 } if row.symbol == "NVDA 20Jun 150P"
    ));

    // Pagination bounds
    assert_eq!(page_bounds(42, 0, 10), (0, 5, 0, 10));
    assert_eq!(page_bounds(42, 4, 10), (4, 5, 40, 42));
    assert_eq!(page_bounds(42, 99, 10), (4, 5, 40, 42));
    assert_eq!(PositionsSummary::of(&rows).unprotected_count, 3);
}

// MARK: Orders Plan Grouping

#[test]
fn orders_group_plans_indents_entry_and_oca_tp_sl_pairs() {
    let base_order = |id: &str, role: OrderRoleKind, badge: &str, status: OrderStatusKind, parent: Option<&str>, oca: Option<&str>| OrderRow {
        id: id.into(),
        origin: TradingOrigin::Paper,
        account_id: "paper:1".into(),
        account_label: "Paper Main".into(),
        underlying: "AAPL".into(),
        instrument_key: "Yahoo:AAPL".into(),
        symbol: "AAPL".into(),
        display_name: "AAPL".into(),
        side: if role == OrderRoleKind::Entry { OrderSide::Buy } else { OrderSide::Sell },
        role,
        role_badge: badge.into(),
        order_type: "LMT".into(),
        filled_qty: if status == OrderStatusKind::Filled { 100.0 } else { 0.0 },
        total_qty: 100.0,
        limit_price: Some(230.0),
        stop_price: None,
        avg_fill_price: None,
        tif: "GTC".into(),
        outside_rth: false,
        status,
        is_external_ro: false,
        source_tag: None,
        timestamp_ms: 1_760_000_000_000,
        parent_id: parent.map(str::to_owned),
        oca_group: oca.map(str::to_owned),
        currency: "USD".into(),
        reason: None,
    };

    let orders = vec![
        base_order("o1", OrderRoleKind::Entry, "Entry", OrderStatusKind::Filled, None, None),
        base_order("o2", OrderRoleKind::TakeProfit, "TP1", OrderStatusKind::Working, Some("o1"), Some("oca-1")),
        base_order("o3", OrderRoleKind::StopLoss, "SL1", OrderStatusKind::Working, Some("o1"), Some("oca-1")),
    ];

    assert_eq!(count_buckets(&orders, None, ""), (2, 1, 3));

    // In `All` bucket, Entry is parent (indent 0), TP1 (Branch) and SL1 (LastBranch) are indent 1.
    let all_rows = build_order_rows(
        &orders,
        &OrdersFilter {
            bucket: OrderBucket::All,
            account: None,
            group_plans: true,
        },
        "",
    );
    assert_eq!(all_rows.len(), 3);
    assert_eq!(all_rows[0].row.id, "o1");
    assert_eq!(all_rows[0].indent, 0);
    assert_eq!(all_rows[1].row.id, "o2");
    assert_eq!(all_rows[1].indent, 1);
    assert_eq!(all_rows[1].bracket, PlanBracket::Branch);
    assert_eq!(all_rows[2].row.id, "o3");
    assert_eq!(all_rows[2].indent, 1);
    assert_eq!(all_rows[2].bracket, PlanBracket::LastBranch);

    // In `Working` bucket (parent Entry already filled), OCA pair groups TP1 -> SL1 directly.
    let work_rows = build_order_rows(
        &orders,
        &OrdersFilter {
            bucket: OrderBucket::Working,
            account: None,
            group_plans: true,
        },
        "",
    );
    assert_eq!(work_rows.len(), 2);
    assert_eq!(work_rows[0].row.id, "o2");
    assert_eq!(work_rows[0].indent, 0);
    assert_eq!(work_rows[1].row.id, "o3");
    assert_eq!(work_rows[1].indent, 1);
    assert_eq!(work_rows[1].bracket, PlanBracket::LastBranch);
}

// MARK: Trades Day Grouping, Combos & Summary View

#[test]
fn trades_day_grouping_combo_collapsing_and_summary_view_work() {
    let day_a = 20_450; // civil day
    let day_b = 20_449;
    let now_ms = day_a * DAY_MS + 14 * 3_600_000;

    let mk = |id: &str, day: i64, sym: &str, action: TradeActionKind, qty: f64, px: f64, pnl: Option<f64>, combo: Option<&str>| TradeRow {
        id: id.into(),
        origin: TradingOrigin::Ibkr,
        account_id: "ibkr:U1".into(),
        account_label: "U1".into(),
        underlying: "AAPL".into(),
        instrument_key: sym.into(),
        symbol: sym.into(),
        display_name: sym.into(),
        action,
        qty,
        price: px,
        currency: "USD".into(),
        exchange: "NASDAQ".into(),
        order_type: "LMT".into(),
        sec_type: "STK".into(),
        commission: Some(-1.0),
        realized_pnl: pnl,
        timestamp_ms: day * DAY_MS + 10 * 3_600_000,
        day_key: day,
        combo_group: combo.map(str::to_owned),
        is_combo_summary: false,
    };

    let trades = vec![
        mk("t1", day_a, "AAPL", TradeActionKind::Bought, 50.0, 230.0, None, None),
        mk("t2", day_a, "AAPL", TradeActionKind::Sold, 50.0, 234.0, Some(200.0), None),
        mk("c1", day_a, "AAPL 240C", TradeActionKind::Sold, 1.0, 3.20, Some(50.0), Some("perm-9")),
        mk("c2", day_a, "AAPL 245C", TradeActionKind::Bought, 1.0, 1.50, Some(-10.0), Some("perm-9")),
        mk("t3", day_b, "MSFT", TradeActionKind::Sold, 10.0, 410.0, Some(-40.0), None),
    ];

    let filter = TradesFilter {
        period: TradePeriod::All,
        account: None,
        summary_view: false,
    };
    let (summary, items) = build_trades_list(
        &trades,
        &filter,
        "",
        now_ms,
        &BTreeSet::new(),
        &BTreeSet::new(),
    );
    // 2 AAPL trades + 1 combo (counted once!) + 1 MSFT trade = 4 trades.
    assert_eq!(summary.trade_count, 4);
    assert!((summary.total_commission - (-5.0)).abs() < 1e-6);
    assert_eq!(summary.total_realized_pnl, Some(200.0));
    // Day A header + 2 executions + 1 collapsed combo parent + Day B header + 1 execution = 6 items.
    assert_eq!(items.len(), 6);
    assert!(matches!(items[0], TradeListItem::DayHeader { day_key, trade_count: 3, .. } if day_key == day_a));
    assert!(items.iter().any(|i| matches!(i, TradeListItem::ComboParent { leg_count: 2, expanded: false, .. })));

    // Expanding combo reveals its 2 leg rows at indent 1.
    let mut expanded_combos = BTreeSet::new();
    expanded_combos.insert(format!("{day_a}:perm-9"));
    let (_, expanded_items) = build_trades_list(
        &trades,
        &filter,
        "",
        now_ms,
        &BTreeSet::new(),
        &expanded_combos,
    );
    assert_eq!(expanded_items.len(), 8);

    // Collapsing Day A hides its rows.
    let mut collapsed = BTreeSet::new();
    collapsed.insert(day_a);
    let (_, collapsed_items) = build_trades_list(
        &trades,
        &filter,
        "",
        now_ms,
        &collapsed,
        &BTreeSet::new(),
    );
    assert_eq!(collapsed_items.len(), 3); // Day A header + Day B header + 1 row

    // Summary view merges AAPL executions on Day A into one VWAP row.
    let summary_filter = TradesFilter {
        period: TradePeriod::Today,
        account: None,
        summary_view: true,
    };
    let (_, sum_items) = build_trades_list(
        &trades,
        &summary_filter,
        "",
        now_ms,
        &BTreeSet::new(),
        &BTreeSet::new(),
    );
    let aapl_sum = sum_items.iter().find_map(|i| match i {
        TradeListItem::SummaryRow {
            symbol,
            bought_qty,
            sold_qty,
            vwap,
            ..
        } if symbol == "AAPL" => Some((*bought_qty, *sold_qty, *vwap)),
        _ => None,
    });
    assert_eq!(aapl_sum, Some((50.0, 50.0, 232.0)));
}

#[test]
fn single_instrument_partial_fills_sharing_perm_id_are_not_misclassified_as_combo_and_vwap_skips_nan() {
    let day = 20_450;
    let now_ms = day * DAY_MS + 14 * 3_600_000;
    let fill = |id: &str, qty: f64, px: f64| TradeRow {
        id: id.into(),
        origin: TradingOrigin::Ibkr,
        account_id: "ibkr:U1".into(),
        account_label: "U1".into(),
        underlying: "AAPL".into(),
        instrument_key: "ibkr:conid:265598".into(),
        symbol: "AAPL".into(),
        display_name: "AAPL".into(),
        action: TradeActionKind::Bought,
        qty,
        price: px,
        currency: "USD".into(),
        exchange: "NASDAQ".into(),
        order_type: "LMT".into(),
        sec_type: "STK".into(),
        commission: Some(-0.50),
        realized_pnl: None,
        timestamp_ms: day * DAY_MS + 10 * 3_600_000,
        day_key: day,
        combo_group: Some("perm-42".into()),
        is_combo_summary: false,
    };

    let partials = vec![fill("f1", 40.0, 230.00), fill("f2", 60.0, 230.10)];
    let (summary, items) = build_trades_list(
        &partials,
        &TradesFilter::default(),
        "",
        now_ms,
        &BTreeSet::new(),
        &BTreeSet::new(),
    );
    assert_eq!(summary.trade_count, 2, "partial fills must NOT collapse into 1 combo");
    assert!(
        !items.iter().any(|i| matches!(i, TradeListItem::ComboParent { .. })),
        "single-instrument partial fills must never emit a ComboParent row"
    );
    assert_eq!(
        items.iter().filter(|i| matches!(i, TradeListItem::Execution { .. })).count(),
        2
    );

    // Summary view VWAP must ignore non-finite prices instead of substituting 0.0.
    let with_nan = vec![fill("f1", 50.0, 230.00), fill("f2", 50.0, f64::NAN)];
    let (_, sum_items) = build_trades_list(
        &with_nan,
        &TradesFilter {
            period: TradePeriod::All,
            account: None,
            summary_view: true,
        },
        "",
        now_ms,
        &BTreeSet::new(),
        &BTreeSet::new(),
    );
    let vwap = sum_items.iter().find_map(|i| match i {
        TradeListItem::SummaryRow { vwap, .. } => Some(*vwap),
        _ => None,
    });
    assert_eq!(vwap, Some(230.0));
}

// MARK: Balances Cushion & Paper Projection

#[test]
fn balances_cushion_tiers_and_paper_projection_compute_cleanly() {
    assert_eq!(normalize_cushion_pct(Some(0.85)), Some(85.0));
    assert_eq!(normalize_cushion_pct(Some(15.0)), Some(15.0));
    assert_eq!(normalize_cushion_pct(Some(f64::NAN)), None);
    assert_eq!(compute_cushion_pct(Some(25_000.0), Some(100_000.0)), Some(25.0));
    assert_eq!(compute_cushion_pct(Some(10_000.0), Some(0.0)), None);

    assert_eq!(cushion_health(Some(25.0)), Some(CushionHealth::Healthy));
    assert_eq!(cushion_health(Some(15.0)), Some(CushionHealth::Caution));
    assert_eq!(cushion_health(Some(8.5)), Some(CushionHealth::Critical));
    assert_eq!(cushion_health(Some(f64::NAN)), None);

    let at_risk = AccountBalances {
        margin_cushion_pct: Some(7.5),
        ..AccountBalances::default()
    };
    assert!(at_risk.is_margin_at_risk());

    // Paper snapshot end-to-end projection with position + working stop + balances.
    let mut paper = PaperTradingSnapshot::default();
    paper.accounts.push(PaperAccount::new(1, "Paper Main", 1_760_000_000_000));
    let aapl = PaperInstrument::chart("AAPL", "Apple Inc.", DataSource::Yahoo);
    paper.quotes.insert(
        aapl.key.clone(),
        PaperQuote {
            instrument_key: aapl.key.clone(),
            bid: Some(232.30),
            ask: Some(232.50),
            last: Some(232.40),
            timestamp: 1_760_000_100_000,
            is_market_open: true,
        },
    );
    paper.positions.push(PaperPosition {
        account_id: 1,
        instrument: aapl.clone(),
        signed_quantity: 100.0,
        average_entry_price: 220.0,
        realized_gross_pnl: 0.0,
        commissions: 0.0,
        opened_at: 1_760_000_000_000,
        updated_at: 1_760_000_000_000,
    });
    paper.orders.push(PaperOrder {
        id: 10,
        account_id: 1,
        instrument: aapl,
        side: PaperOrderSide::Sell,
        kind: PaperOrderType::Stop,
        original_quantity: 80.0,
        filled_quantity: 0.0,
        average_fill_price: None,
        limit_price: None,
        stop_price: Some(215.0),
        time_in_force: PaperTimeInForce::GoodTilCanceled,
        status: PaperOrderStatus::Working,
        role: PaperOrderRole::StopLoss,
        parent_order_id: None,
        take_profit: None,
        stop_loss: None,
        oco_group_id: None,
        stop_triggered: false,
        reserved_margin: 0.0,
        rejection_reason: None,
        created_at: 1_760_000_010_000,
        updated_at: 1_760_000_010_000,
    });

    let quotes: MarketQuoteMarks = HashMap::new();
    let proj = project_paper(&paper, &quotes, 1_760_000_200_000);
    assert_eq!(proj.accounts.len(), 1);
    assert_eq!(proj.positions.len(), 1);
    assert_eq!(proj.positions[0].protection.state, ProtectionState::Partial);
    assert_eq!(proj.positions[0].protection.ratio_text(), "80/100");
    assert_eq!(proj.balances.len(), 1);
    assert!(proj.balances[0].net_liquidation.is_some());
    assert_eq!(
        proj.balances[0].net_liquidation.as_ref().unwrap().amount,
        101_240.0
    );
    assert_eq!(
        BalanceMoney::new(f64::NAN, "USD"),
        None
    );
}
