use super::balances::BalancesView;
use super::orders::OrdersView;
use super::positions::PositionsView;
use super::trades::TradesView;
use super::{TradingPanelContext, TradingPanelEvent};
use crate::model::panel::trading::balances::{
    AccountBalances, BalanceMoney, CurrencyBalanceRow, MarginOutlook,
};
use crate::model::panel::trading::orders::{
    OrderBucket, OrderRoleKind, OrderRow, OrderSide, OrderStatusKind, OrdersFilter,
};
use crate::model::panel::trading::positions::{PositionAssetKind, PositionRow};
use crate::model::panel::trading::protection::{ProtectionOrderInput, evaluate_protection};
use crate::model::panel::trading::trades::{TradeActionKind, TradePeriod, TradeRow, TradesFilter};
use crate::model::panel::trading::{
    AccountOption, DAY_MS, PRIVACY_MASK, TradingOrigin, TradingSnapshot, TradingStatus,
};
use crate::ui::render_tests::{Screen, gallery_dir};
use crate::ui::theme::{self, AppTheme};
use eframe::egui::vec2;

pub(crate) const SAMPLE_NOW_MS: i64 = 20_452 * DAY_MS + 14 * 3_600_000 + 23 * 60_000;

pub(crate) fn sample_trading_snapshot() -> TradingSnapshot {
    let day_today = SAMPLE_NOW_MS.div_euclid(DAY_MS);
    let day_prev = day_today - 1;

    let prot_orders = vec![
        // AAPL: 80/100 Partial stop protection
        ProtectionOrderInput {
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            instrument_key: "ibkr:AAPL".into(),
            side: OrderSide::Sell,
            remaining_qty: 80.0,
            is_protective_stop: true,
            is_closing_exit: true,
            outside_rth: true,
            pending_cancel: false,
            oca_group: Some("oca-aapl-1".into()),
        },
        // MES Mar27: 2/2 Full Protected
        ProtectionOrderInput {
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            instrument_key: "ibkr:MES".into(),
            side: OrderSide::Sell,
            remaining_qty: 2.0,
            is_protective_stop: true,
            is_closing_exit: true,
            outside_rth: true,
            pending_cancel: false,
            oca_group: Some("oca-mes-1".into()),
        },
        // NVDA: 120/100 Over-allocated!
        ProtectionOrderInput {
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            instrument_key: "Yahoo:NVDA".into(),
            side: OrderSide::Sell,
            remaining_qty: 70.0,
            is_protective_stop: true,
            is_closing_exit: true,
            outside_rth: true,
            pending_cancel: false,
            oca_group: None,
        },
        ProtectionOrderInput {
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            instrument_key: "Yahoo:NVDA".into(),
            side: OrderSide::Sell,
            remaining_qty: 50.0,
            is_protective_stop: true,
            is_closing_exit: true,
            outside_rth: true,
            pending_cancel: false,
            oca_group: None,
        },
        // MSFT: 50/50 RTH only
        ProtectionOrderInput {
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            instrument_key: "Yahoo:MSFT".into(),
            side: OrderSide::Sell,
            remaining_qty: 50.0,
            is_protective_stop: true,
            is_closing_exit: true,
            outside_rth: false,
            pending_cancel: false,
            oca_group: None,
        },
    ];

    let accounts = vec![
        AccountOption {
            id: "ibkr:U4821000".into(),
            label: "Margin ••4821".into(),
            origin: TradingOrigin::Ibkr,
            is_live: true,
            base_currency: "CAD".into(),
        },
        AccountOption {
            id: "paper:1".into(),
            label: "Paper Main".into(),
            origin: TradingOrigin::Paper,
            is_live: false,
            base_currency: "USD".into(),
        },
    ];

    let positions = vec![
        PositionRow {
            id: "p1".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "AAPL".into(),
            instrument_key: "ibkr:AAPL".into(),
            symbol: "AAPL".into(),
            display_name: "Apple Inc.".into(),
            exchange: "NASDAQ".into(),
            asset_kind: PositionAssetKind::Stock,
            currency: "USD".into(),
            base_currency: "CAD".into(),
            fx_rate_to_base: Some(1.3842),
            signed_qty: 100.3,
            multiplier: 1.0,
            avg_price: 214.05,
            last_price: Some(232.40),
            change_pct: Some(1.42),
            daily_pnl: Some(310.0),
            unrealized_pnl: Some(1_840.50),
            unrealized_pct: Some(8.57),
            realized_pnl: None, // Unset -> must render as —
            market_value: Some(23_309.72),
            cost_basis: Some(21_469.22),
            is_delayed: false,
            is_canadian: false,
            protection: evaluate_protection(
                TradingOrigin::Ibkr,
                "ibkr:U4821000",
                "ibkr:AAPL",
                100.3,
                &prot_orders,
            ),
        },
        PositionRow {
            id: "p2".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "AAPL".into(),
            instrument_key: "ibkr:AAPL260116C240".into(),
            symbol: "AAPL 16Jan 240C".into(),
            display_name: "AAPL 16Jan 240C".into(),
            exchange: "OPRA".into(),
            asset_kind: PositionAssetKind::Option,
            currency: "USD".into(),
            base_currency: "CAD".into(),
            fx_rate_to_base: Some(1.3842),
            signed_qty: -1.0,
            multiplier: 100.0,
            avg_price: 4.38,
            last_price: Some(3.20),
            change_pct: Some(-4.20),
            daily_pnl: Some(42.0),
            unrealized_pnl: Some(118.0),
            unrealized_pct: Some(26.94),
            realized_pnl: Some(0.0),
            market_value: Some(-320.0),
            cost_basis: Some(438.0),
            is_delayed: false,
            is_canadian: false,
            protection: evaluate_protection(
                TradingOrigin::Ibkr,
                "ibkr:U4821000",
                "ibkr:AAPL260116C240",
                -1.0,
                &prot_orders,
            ),
        },
        PositionRow {
            id: "p3".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "SHOP".into(),
            instrument_key: "ibkr:SHOP".into(),
            symbol: "SHOP".into(),
            display_name: "Shopify Inc.".into(),
            exchange: "TSX".into(),
            asset_kind: PositionAssetKind::Stock,
            currency: "CAD".into(),
            base_currency: "CAD".into(),
            fx_rate_to_base: Some(1.0),
            signed_qty: 50.0,
            multiplier: 1.0,
            avg_price: 129.80,
            last_price: Some(148.20),
            change_pct: Some(0.64),
            daily_pnl: Some(110.0),
            unrealized_pnl: Some(920.0),
            unrealized_pct: Some(14.18),
            realized_pnl: Some(245.0),
            market_value: Some(7_410.0),
            cost_basis: Some(6_490.0),
            is_delayed: false,
            is_canadian: true,
            protection: evaluate_protection(
                TradingOrigin::Ibkr,
                "ibkr:U4821000",
                "ibkr:SHOP",
                50.0,
                &prot_orders,
            ),
        },
        PositionRow {
            id: "p4".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "MES".into(),
            instrument_key: "ibkr:MES".into(),
            symbol: "MES Mar27".into(),
            display_name: "Micro E-mini S&P 500".into(),
            exchange: "CME".into(),
            asset_kind: PositionAssetKind::Future,
            currency: "USD".into(),
            base_currency: "CAD".into(),
            fx_rate_to_base: Some(1.3842),
            signed_qty: 2.0,
            multiplier: 5.0,
            avg_price: 5_994.50,
            last_price: Some(6_042.50),
            change_pct: Some(0.41),
            daily_pnl: Some(240.0),
            unrealized_pnl: Some(480.0),
            unrealized_pct: Some(0.80),
            realized_pnl: None,
            market_value: Some(60_425.0),
            cost_basis: Some(59_945.0),
            is_delayed: false,
            is_canadian: false,
            protection: evaluate_protection(
                TradingOrigin::Ibkr,
                "ibkr:U4821000",
                "ibkr:MES",
                2.0,
                &prot_orders,
            ),
        },
        PositionRow {
            id: "p5".into(),
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            account_label: "Paper Main".into(),
            underlying: "NVDA".into(),
            instrument_key: "Yahoo:NVDA".into(),
            symbol: "NVDA".into(),
            display_name: "NVIDIA Corp.".into(),
            exchange: "NASDAQ".into(),
            asset_kind: PositionAssetKind::Stock,
            currency: "USD".into(),
            base_currency: "USD".into(),
            fx_rate_to_base: Some(1.0),
            signed_qty: 100.0,
            multiplier: 1.0,
            avg_price: 138.40,
            last_price: Some(135.20),
            change_pct: Some(-2.31),
            daily_pnl: Some(-320.0),
            unrealized_pnl: Some(-320.0),
            unrealized_pct: Some(-2.31),
            realized_pnl: Some(-12.50),
            market_value: Some(13_520.0),
            cost_basis: Some(13_840.0),
            is_delayed: false,
            is_canadian: false,
            protection: evaluate_protection(
                TradingOrigin::Paper,
                "paper:1",
                "Yahoo:NVDA",
                100.0,
                &prot_orders,
            ),
        },
        PositionRow {
            id: "p6".into(),
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            account_label: "Paper Main".into(),
            underlying: "MSFT".into(),
            instrument_key: "Yahoo:MSFT".into(),
            symbol: "MSFT".into(),
            display_name: "Microsoft Corp.".into(),
            exchange: "NASDAQ".into(),
            asset_kind: PositionAssetKind::Stock,
            currency: "USD".into(),
            base_currency: "USD".into(),
            fx_rate_to_base: Some(1.0),
            signed_qty: 50.0,
            multiplier: 1.0,
            avg_price: 418.00,
            last_price: Some(424.60),
            change_pct: Some(0.02), // |v| < 0.05 -> 0.0%
            daily_pnl: Some(125.0),
            unrealized_pnl: Some(330.0),
            unrealized_pct: Some(1.58),
            realized_pnl: None,
            market_value: Some(21_230.0),
            cost_basis: Some(20_900.0),
            is_delayed: false,
            is_canadian: false,
            protection: evaluate_protection(
                TradingOrigin::Paper,
                "paper:1",
                "Yahoo:MSFT",
                50.0,
                &prot_orders,
            ),
        },
    ];

    let orders = vec![
        OrderRow {
            id: "o-entry".into(),
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            account_label: "Paper Main".into(),
            underlying: "AAPL".into(),
            instrument_key: "Yahoo:AAPL".into(),
            symbol: "AAPL".into(),
            display_name: "AAPL".into(),
            side: OrderSide::Buy,
            role: OrderRoleKind::Entry,
            role_badge: "Entry".into(),
            order_type: "LMT".into(),
            filled_qty: 100.0,
            total_qty: 100.0,
            limit_price: Some(230.00),
            stop_price: None,
            avg_fill_price: Some(230.00),
            tif: "GTC".into(),
            outside_rth: true,
            status: OrderStatusKind::Filled,
            is_external_ro: false,
            source_tag: None,
            timestamp_ms: SAMPLE_NOW_MS - 3_600_000,
            parent_id: None,
            oca_group: None,
            currency: "USD".into(),
            reason: None,
        },
        OrderRow {
            id: "o-tp1".into(),
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            account_label: "Paper Main".into(),
            underlying: "AAPL".into(),
            instrument_key: "Yahoo:AAPL".into(),
            symbol: "AAPL".into(),
            display_name: "AAPL".into(),
            side: OrderSide::Sell,
            role: OrderRoleKind::TakeProfit,
            role_badge: "TP1".into(),
            order_type: "LMT".into(),
            filled_qty: 0.0,
            total_qty: 50.0,
            limit_price: Some(245.00),
            stop_price: None,
            avg_fill_price: None,
            tif: "GTC".into(),
            outside_rth: true,
            status: OrderStatusKind::Working,
            is_external_ro: false,
            source_tag: None,
            timestamp_ms: SAMPLE_NOW_MS - 3_500_000,
            parent_id: Some("o-entry".into()),
            oca_group: Some("oca-1".into()),
            currency: "USD".into(),
            reason: None,
        },
        OrderRow {
            id: "o-sl1".into(),
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            account_label: "Paper Main".into(),
            underlying: "AAPL".into(),
            instrument_key: "Yahoo:AAPL".into(),
            symbol: "AAPL".into(),
            display_name: "AAPL".into(),
            side: OrderSide::Sell,
            role: OrderRoleKind::StopLoss,
            role_badge: "SL1".into(),
            order_type: "STP".into(),
            filled_qty: 0.0,
            total_qty: 50.0,
            limit_price: None,
            stop_price: Some(224.00),
            avg_fill_price: None,
            tif: "GTC".into(),
            outside_rth: false,
            status: OrderStatusKind::Working,
            is_external_ro: false,
            source_tag: None,
            timestamp_ms: SAMPLE_NOW_MS - 3_500_000,
            parent_id: Some("o-entry".into()),
            oca_group: Some("oca-1".into()),
            currency: "USD".into(),
            reason: None,
        },
        OrderRow {
            id: "o-sl2".into(),
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            account_label: "Paper Main".into(),
            underlying: "AAPL".into(),
            instrument_key: "Yahoo:AAPL".into(),
            symbol: "AAPL".into(),
            display_name: "AAPL".into(),
            side: OrderSide::Sell,
            role: OrderRoleKind::StopLoss,
            role_badge: "SL2".into(),
            order_type: "STP-LMT".into(),
            filled_qty: 20.0,
            total_qty: 50.0,
            limit_price: Some(221.50),
            stop_price: Some(222.00),
            avg_fill_price: Some(221.80),
            tif: "GTC".into(),
            outside_rth: true,
            status: OrderStatusKind::PartlyFilled,
            is_external_ro: false,
            source_tag: None,
            timestamp_ms: SAMPLE_NOW_MS - 1_200_000,
            parent_id: Some("o-entry".into()),
            oca_group: Some("oca-2".into()),
            currency: "USD".into(),
            reason: None,
        },
        OrderRow {
            id: "o-ibkr-ro".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "MSFT".into(),
            instrument_key: "ibkr:MSFT".into(),
            symbol: "MSFT".into(),
            display_name: "MSFT".into(),
            side: OrderSide::Buy,
            role: OrderRoleKind::Standalone,
            role_badge: String::new(),
            order_type: "LMT".into(),
            filled_qty: 0.0,
            total_qty: 20.0,
            limit_price: Some(410.00),
            stop_price: None,
            avg_fill_price: None,
            tif: "DAY".into(),
            outside_rth: false,
            status: OrderStatusKind::ExternalRo,
            is_external_ro: true,
            source_tag: Some("IBKR Mobile".into()),
            timestamp_ms: SAMPLE_NOW_MS - 900_000,
            parent_id: None,
            oca_group: None,
            currency: "USD".into(),
            reason: None,
        },
        OrderRow {
            id: "o-rej".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "SHOP".into(),
            instrument_key: "ibkr:SHOP".into(),
            symbol: "SHOP".into(),
            display_name: "SHOP".into(),
            side: OrderSide::Buy,
            role: OrderRoleKind::Standalone,
            role_badge: String::new(),
            order_type: "LMT".into(),
            filled_qty: 0.0,
            total_qty: 25.0,
            limit_price: Some(145.00),
            stop_price: None,
            avg_fill_price: None,
            tif: "DAY".into(),
            outside_rth: false,
            status: OrderStatusKind::Rejected,
            is_external_ro: true,
            source_tag: Some("IBKR".into()),
            timestamp_ms: SAMPLE_NOW_MS - 7_200_000,
            parent_id: None,
            oca_group: None,
            currency: "CAD".into(),
            reason: Some("Canadian exchange order rejected".into()),
        },
    ];

    let trades = vec![
        TradeRow {
            id: "t1".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "AAPL".into(),
            instrument_key: "ibkr:AAPL".into(),
            symbol: "AAPL".into(),
            display_name: "AAPL".into(),
            action: TradeActionKind::Sold,
            qty: 50.0,
            price: 232.40,
            currency: "USD".into(),
            exchange: "NASDAQ".into(),
            order_type: "LMT".into(),
            sec_type: "STK".into(),
            commission: Some(-0.50),
            realized_pnl: Some(1_040.50),
            timestamp_ms: day_today * DAY_MS + 14 * 3_600_000 + 12 * 60_000 + 8_000,
            day_key: day_today,
            combo_group: None,
            is_combo_summary: false,
        },
        TradeRow {
            id: "t2".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "AMZN".into(),
            instrument_key: "ibkr:AMZN_210P".into(),
            symbol: "AMZN 18Jul 210P".into(),
            display_name: "AMZN 18Jul 210P".into(),
            action: TradeActionKind::Sold,
            qty: 1.0,
            price: 3.40,
            currency: "USD".into(),
            exchange: "SMART".into(),
            order_type: "LMT".into(),
            sec_type: "OPT".into(),
            commission: Some(-0.65),
            realized_pnl: None,
            timestamp_ms: day_today * DAY_MS + 11 * 3_600_000 + 5 * 60_000 + 31_000,
            day_key: day_today,
            combo_group: Some("perm-amzn-1".into()),
            is_combo_summary: false,
        },
        TradeRow {
            id: "t3".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "AMZN".into(),
            instrument_key: "ibkr:AMZN_235C".into(),
            symbol: "AMZN 18Jul 235C".into(),
            display_name: "AMZN 18Jul 235C".into(),
            action: TradeActionKind::Bought,
            qty: 1.0,
            price: 2.20,
            currency: "USD".into(),
            exchange: "SMART".into(),
            order_type: "LMT".into(),
            sec_type: "OPT".into(),
            commission: Some(-0.65),
            realized_pnl: None,
            timestamp_ms: day_today * DAY_MS + 11 * 3_600_000 + 5 * 60_000 + 31_000,
            day_key: day_today,
            combo_group: Some("perm-amzn-1".into()),
            is_combo_summary: false,
        },
        TradeRow {
            id: "t4".into(),
            origin: TradingOrigin::Ibkr,
            account_id: "ibkr:U4821000".into(),
            account_label: "Margin ••4821".into(),
            underlying: "MES".into(),
            instrument_key: "ibkr:MES".into(),
            symbol: "MES Mar27".into(),
            display_name: "MES Mar27".into(),
            action: TradeActionKind::Bought,
            qty: 2.0,
            price: 6_030.50,
            currency: "USD".into(),
            exchange: "CME".into(),
            order_type: "MKT".into(),
            sec_type: "FUT".into(),
            commission: Some(-1.24),
            realized_pnl: Some(380.00),
            timestamp_ms: day_today * DAY_MS + 9 * 3_600_000 + 41 * 60_000 + 12_000,
            day_key: day_today,
            combo_group: None,
            is_combo_summary: false,
        },
        TradeRow {
            id: "t5".into(),
            origin: TradingOrigin::Paper,
            account_id: "paper:1".into(),
            account_label: "Paper Main".into(),
            underlying: "NVDA".into(),
            instrument_key: "Yahoo:NVDA".into(),
            symbol: "NVDA".into(),
            display_name: "NVDA".into(),
            action: TradeActionKind::Sold,
            qty: 40.0,
            price: 135.20,
            currency: "USD".into(),
            exchange: "NASDAQ".into(),
            order_type: "LMT".into(),
            sec_type: "STK".into(),
            commission: Some(-1.00),
            realized_pnl: Some(-210.00),
            timestamp_ms: day_prev * DAY_MS + 15 * 3_600_000 + 20 * 60_000,
            day_key: day_prev,
            combo_group: None,
            is_combo_summary: false,
        },
    ];

    let balances = vec![AccountBalances {
        account_id: "ibkr:U4821000".into(),
        account_label: "Margin ••4821".into(),
        origin: TradingOrigin::Ibkr,
        is_live: true,
        base_currency: "CAD".into(),
        updated_ms: Some(SAMPLE_NOW_MS - 120_000),
        pnl_updated_ms: Some(SAMPLE_NOW_MS),
        resetting: false,
        net_liquidation: BalanceMoney::new(142_810.00, "CAD"),
        net_liq_uncertainty: None,
        equity_with_loan: BalanceMoney::new(142_400.00, "CAD"),
        gross_position_value: BalanceMoney::new(118_900.00, "CAD"),
        total_cash: BalanceMoney::new(23_910.00, "CAD"),
        settled_cash: BalanceMoney::new(21_100.00, "CAD"),
        unsettled_cash: BalanceMoney::new(2_810.00, "CAD"),
        month_interest: BalanceMoney::new(-14.20, "CAD"),
        accrued_dividends: BalanceMoney::new(86.40, "CAD"),
        pending_card_charges: None,
        initial_margin: MarginOutlook {
            current: BalanceMoney::new(28_400.00, "CAD"),
            look_ahead: BalanceMoney::new(31_200.00, "CAD"),
            no_discounts: BalanceMoney::new(31_200.00, "CAD"),
            post_expiry: None,
        },
        maintenance_margin: MarginOutlook {
            current: BalanceMoney::new(21_300.00, "CAD"),
            look_ahead: BalanceMoney::new(23_400.00, "CAD"),
            no_discounts: BalanceMoney::new(23_400.00, "CAD"),
            post_expiry: BalanceMoney::new(0.0, "CAD"),
        },
        look_ahead_next_change_ms: Some(SAMPLE_NOW_MS + 3_600_000),
        available_funds: MarginOutlook {
            current: BalanceMoney::new(114_000.00, "CAD"),
            look_ahead: BalanceMoney::new(111_200.00, "CAD"),
            no_discounts: BalanceMoney::new(111_200.00, "CAD"),
            post_expiry: None,
        },
        excess_liquidity: MarginOutlook {
            current: BalanceMoney::new(121_510.00, "CAD"),
            look_ahead: BalanceMoney::new(119_410.00, "CAD"),
            no_discounts: BalanceMoney::new(119_410.00, "CAD"),
            post_expiry: BalanceMoney::new(0.0, "CAD"),
        },
        buying_power: BalanceMoney::new(456_000.00, "CAD"),
        margin_cushion_pct: Some(85.1),
        currencies: vec![
            CurrencyBalanceRow {
                currency: "BASE".into(),
                total_cash: Some(23_910.00),
                settled_cash: Some(21_100.00),
                fx_cash: None,
                interest: Some(-14.20),
                stock: Some(114_200.00),
                options: Some(4_700.00),
                futures: Some(664.42),
                future_options: None,
                net_liquidation: Some(142_810.00),
                unrealized_pnl: Some(8_410.00),
                realized_pnl: Some(1_665.50),
                fx_rate: Some(1.0),
            },
            CurrencyBalanceRow {
                currency: "CAD".into(),
                total_cash: Some(8_410.00),
                settled_cash: Some(8_410.00),
                fx_cash: None,
                interest: Some(-3.10),
                stock: Some(32_100.00),
                options: Some(0.0),
                futures: Some(0.0),
                future_options: None,
                net_liquidation: Some(40_510.00),
                unrealized_pnl: Some(1_120.00),
                realized_pnl: Some(245.00),
                fx_rate: Some(1.0),
            },
            CurrencyBalanceRow {
                currency: "USD".into(),
                total_cash: Some(11_197.80),
                settled_cash: Some(9_174.98),
                fx_cash: None,
                interest: Some(-8.02),
                stock: Some(59_312.00),
                options: Some(3_395.00),
                futures: Some(480.00),
                future_options: None,
                net_liquidation: Some(73_905.00),
                unrealized_pnl: Some(5_266.00),
                realized_pnl: Some(1_026.22),
                fx_rate: Some(1.3842),
            },
        ],
    }];

    TradingSnapshot {
        accounts,
        positions,
        orders,
        trades,
        balances,
        has_paper: true,
        has_ibkr: true,
        ibkr_read_only: true,
        status: TradingStatus::Ready,
        generated_at_ms: SAMPLE_NOW_MS,
        ibkr_confirmed_ms: Some(SAMPLE_NOW_MS),
    }
}

#[test]
fn privacy_mode_hides_all_money_and_account_numbers_across_all_four_panels() {
    let snap = sample_trading_snapshot();
    let ctx = TradingPanelContext {
        linked_symbol: None,
        linked: true,
        privacy_mode: true,
        now_ms: SAMPLE_NOW_MS,
    };

    let mut pos = PositionsView::default();
    let mut ord = OrdersView::with_filter(OrdersFilter {
        bucket: OrderBucket::All,
        account: None,
        group_plans: true,
    });
    let mut trd = TradesView::with_filter(TradesFilter {
        period: TradePeriod::All,
        account: None,
        summary_view: false,
    });
    let mut bal = BalancesView::default();

    for (name, draw) in [
        ("positions", Box::new(|ui: &mut eframe::egui::Ui| { let _ = pos.show(ui, &snap, &ctx); }) as Box<dyn FnMut(&mut eframe::egui::Ui)>),
        ("orders", Box::new(|ui: &mut eframe::egui::Ui| { let _ = ord.show(ui, &snap, &ctx); })),
        ("trades", Box::new(|ui: &mut eframe::egui::Ui| { let _ = trd.show(ui, &snap, &ctx); })),
        ("balances", Box::new(|ui: &mut eframe::egui::Ui| { let _ = bal.show(ui, &snap, &ctx); })),
    ] {
        let mut draw = draw;
        let mut screen = Screen::new(vec2(960.0, 560.0));
        let mut last = None;
        for _ in 0..2 {
            last = Some(screen.run(Vec::new(), |ui| draw(ui)));
        }
        let words = Screen::words(&last.unwrap());
        assert!(
            words.iter().any(|w| w.contains(PRIVACY_MASK)),
            "{name} must show privacy mask under privacy_mode=true: {words:?}"
        );
        for leaked in [
            "142,810", "1,840", "456,000", "4821", "1,040.50", "100.3", "80/100.3", "120/100!",
            "50/50", "2/2",
        ] {
            assert!(
                !words.iter().any(|w| w.contains(leaked)),
                "{name} leaked '{leaked}' under privacy_mode=true: {words:?}"
            );
        }
    }
}

#[test]
fn empty_unconfigured_snapshot_renders_read_only_guidance_for_all_four_panels() {
    let empty = TradingSnapshot::default();
    let ctx = TradingPanelContext {
        linked_symbol: None,
        linked: false,
        privacy_mode: false,
        now_ms: SAMPLE_NOW_MS,
    };
    let mut pos = PositionsView::default();
    let mut ord = OrdersView::default();
    let mut trd = TradesView::default();
    let mut bal = BalancesView::default();

    for (name, mut draw) in [
        ("positions", Box::new(|ui: &mut eframe::egui::Ui| { let _ = pos.show(ui, &empty, &ctx); }) as Box<dyn FnMut(&mut eframe::egui::Ui)>),
        ("orders", Box::new(|ui: &mut eframe::egui::Ui| { let _ = ord.show(ui, &empty, &ctx); })),
        ("trades", Box::new(|ui: &mut eframe::egui::Ui| { let _ = trd.show(ui, &empty, &ctx); })),
        ("balances", Box::new(|ui: &mut eframe::egui::Ui| { let _ = bal.show(ui, &empty, &ctx); })),
    ] {
        let mut screen = Screen::new(vec2(640.0, 420.0));
        let out = screen.run(Vec::new(), |ui| draw(ui));
        let words = Screen::words(&out);
        assert!(
            words.iter().any(|w| w.contains("Read-only view")),
            "{name} empty state missing read-only guidance: {words:?}"
        );
    }
}

#[test]
fn balances_has_no_deposit_funds_cta() {
    let snap = sample_trading_snapshot();
    let ctx = TradingPanelContext {
        linked_symbol: None,
        linked: false,
        privacy_mode: false,
        now_ms: SAMPLE_NOW_MS,
    };
    let mut bal = BalancesView::default();
    let mut screen = Screen::new(vec2(1180.0, 720.0));
    let out = screen.run(Vec::new(), |ui| {
        let _ = bal.show(ui, &snap, &ctx);
    });
    let words = Screen::words(&out);
    assert!(
        !words.iter().any(|w| w.to_ascii_lowercase().contains("deposit")),
        "Balances panel must NEVER render a Deposit Funds CTA: {words:?}"
    );
    assert!(words.iter().any(|w| w.contains("Margin cushion")));
    assert!(words.iter().any(|w| w.contains("85.1%")));
}

/// Offscreen PNG gallery for all 4 Trading Desk panels in Dark & Light themes plus Tier S 320px:
/// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib ui::panel::trading::tests::gallery_trading_desk_panels -- --ignored`
#[test]
#[ignore = "writes images for a person to look at"]
fn gallery_trading_desk_panels() {
    if gallery_dir().is_none() {
        return;
    }
    let _guard = theme::RestoreDefaultTheme;
    let snap = sample_trading_snapshot();
    let ctx = TradingPanelContext {
        linked_symbol: Some("AAPL"),
        linked: true,
        privacy_mode: false,
        now_ms: SAMPLE_NOW_MS,
    };

    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        // 1. Positions (Tier L, Protection Keeper + Option Grouping)
        {
            let mut view = PositionsView::default();
            view.filter.group_options = true;
            let mut screen = Screen::new(vec2(1040.0, 480.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let _ = view.show(ui, &snap, &ctx);
                }));
            }
            screen.save(&format!("trading-positions-{theme_name}"), last.unwrap());
        }

        // 2. Orders (Tier L, Grouped Entry + TP1/SL1/SL2 + External RO badge)
        {
            let mut view = OrdersView::with_filter(OrdersFilter {
                bucket: OrderBucket::All,
                account: None,
                group_plans: true,
            });
            let mut screen = Screen::new(vec2(1040.0, 440.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let _ = view.show(ui, &snap, &ctx);
                }));
            }
            screen.save(&format!("trading-orders-{theme_name}"), last.unwrap());
        }

        // 3. Trades (Tier L, Period Summary Strip + Day Headers + Combo Parent)
        {
            let mut view = TradesView::with_filter(TradesFilter {
                period: TradePeriod::All,
                account: None,
                summary_view: false,
            });
            let mut screen = Screen::new(vec2(1040.0, 460.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let _ = view.show(ui, &snap, &ctx);
                }));
            }
            screen.save(&format!("trading-trades-{theme_name}"), last.unwrap());
        }

        // 4. Balances (Tier L, 4 Flat Cards + 4-column Margin Matrix + Currency Table)
        {
            let mut view = BalancesView::default();
            let mut screen = Screen::new(vec2(1180.0, 620.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let _ = view.show(ui, &snap, &ctx);
                }));
            }
            screen.save(&format!("trading-balances-{theme_name}"), last.unwrap());
        }
    }

    // 5. Tier S 320px compact strip (Positions + Orders + Trades + Balances side-by-side at 320px each)
    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let mut pos = PositionsView::default();
        let mut ord = OrdersView::with_filter(OrdersFilter {
            bucket: OrderBucket::Working,
            account: None,
            group_plans: true,
        });
        let mut trd = TradesView::with_filter(TradesFilter {
            period: TradePeriod::All,
            account: None,
            summary_view: false,
        });
        let mut bal = BalancesView::default();
        let mut screen = Screen::new(vec2(1310.0, 420.0));
        theme::apply(&screen.ctx, app_theme);
        let mut last = None;
        for _ in 0..3 {
            last = Some(screen.run(Vec::new(), |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    for idx in 0..4 {
                        ui.allocate_ui_with_layout(
                            vec2(320.0, 412.0),
                            eframe::egui::Layout::top_down(eframe::egui::Align::Min),
                            |ui| {
                                eframe::egui::Frame::new()
                                    .stroke(eframe::egui::Stroke::new(1.0, theme::border()))
                                    .show(ui, |ui| {
                                        ui.set_min_size(vec2(318.0, 410.0));
                                        ui.set_max_size(vec2(318.0, 410.0));
                                        match idx {
                                            0 => {
                                                let _ = pos.show(ui, &snap, &ctx);
                                            }
                                            1 => {
                                                let _ = ord.show(ui, &snap, &ctx);
                                            }
                                            2 => {
                                                let _ = trd.show(ui, &snap, &ctx);
                                            }
                                            _ => {
                                                let _ = bal.show(ui, &snap, &ctx);
                                            }
                                        }
                                    });
                            },
                        );
                    }
                });
            }));
        }
        screen.save(&format!("trading-tier-s-320px-{theme_name}"), last.unwrap());
    }
}

#[test]
fn order_tooltip_redacts_broker_reason_and_balances_never_shows_other_account() {
    let mut snap = sample_trading_snapshot();
    // 1. Order tooltip redacts dollar amounts & account IDs in broker reason under Privacy Mode.
    let mut ord = snap.orders[0].clone();
    ord.reason = Some("Margin shortfall $14,250 on U4821000".into());
    let masked = super::orders::build_order_tooltip(&ord, true);
    assert!(!masked.contains("14,250"), "masked tooltip leaked amount: {masked}");
    assert!(!masked.contains("4821000"), "masked tooltip leaked account: {masked}");
    assert!(masked.contains(PRIVACY_MASK));

    // 2. BalancesView: selecting an account present in `snapshot.accounts` that has no balances
    //    loaded yet MUST return None (and render "No balance data yet"), NOT another account!
    let mut bal_view = BalancesView::default();
    bal_view.filter.account = Some("paper:1".into()); // in snap.accounts, NOT in snap.balances
    assert!(
        bal_view.resolve_account(&snap).is_none(),
        "must not silently fall back to ibkr:U4821000's balances when paper:1 is selected"
    );
    let ctx = TradingPanelContext {
        linked_symbol: None,
        linked: false,
        privacy_mode: false,
        now_ms: SAMPLE_NOW_MS,
    };
    let mut screen = Screen::new(vec2(640.0, 420.0));
    let out = screen.run(Vec::new(), |ui| {
        let _ = bal_view.show(ui, &snap, &ctx);
    });
    let words = Screen::words(&out);
    assert!(words.iter().any(|w| w.contains("No balance data yet")));
    assert!(!words.iter().any(|w| w.contains("142,810")));

    // Removed account not in `snapshot.accounts` falls back cleanly to first available balance.
    snap.accounts.retain(|a| a.id != "paper:1");
    assert!(bal_view.resolve_account(&snap).is_some());

    let _ev = TradingPanelEvent::OpenSymbol("AAPL".into());
}
