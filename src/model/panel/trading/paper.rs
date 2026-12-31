//! Pure projection from [`PaperTradingSnapshot`] into the unified read-only trading desk
//! snapshot structures (accounts, positions with Protection Keeper, orders with Exit-Plan
//! grouping, trades with realized P&L, and per-account balances).

use super::balances::{
    AccountBalances, BalanceMoney, CurrencyBalanceRow, MarginOutlook, compute_cushion_pct,
};
use super::orders::{OrderRoleKind, OrderRow, OrderSide, OrderStatusKind};
use super::positions::{PositionAssetKind, PositionRow};
use super::protection::{ProtectionOrderInput, evaluate_protection};
use super::trades::{TradeActionKind, TradeRow};
use super::{AccountOption, DAY_MS, TradingOrigin, finite, normalize_underlying};
use crate::model::paper::{
    PaperAccount, PaperAssetClass, PaperInstrument, PaperOrder, PaperOrderRole, PaperOrderSide,
    PaperOrderStatus, PaperOrderType, PaperPosition, PaperTimeInForce, PaperTradingSnapshot,
};
use local_charts_market_core::market::option;
use std::collections::HashMap;

/// Quote tuple `(last_price, change_pct)` passed in from `WatchlistQuoteBook` for paper marks.
pub type MarketQuoteMarks = HashMap<String, (Option<f64>, Option<f64>)>;

/// Projected paper-trading outputs merged into [`super::TradingSnapshot`].
#[derive(Clone, Debug, Default)]
pub struct PaperDeskProjection {
    pub accounts: Vec<AccountOption>,
    pub positions: Vec<PositionRow>,
    pub orders: Vec<OrderRow>,
    pub trades: Vec<TradeRow>,
    pub balances: Vec<AccountBalances>,
}

/// Projects a [`PaperTradingSnapshot`] into read-only trading desk rows.
pub fn project_paper(
    snapshot: &PaperTradingSnapshot,
    market_quotes: &MarketQuoteMarks,
    now_ms: i64,
) -> PaperDeskProjection {
    let mut out = PaperDeskProjection::default();
    if snapshot.accounts.is_empty() {
        return out;
    }

    let acct_map: HashMap<u64, &PaperAccount> =
        snapshot.accounts.iter().map(|a| (a.id, a)).collect();

    for acct in &snapshot.accounts {
        out.accounts.push(AccountOption {
            id: paper_account_id(acct.id),
            label: acct.name.clone(),
            origin: TradingOrigin::Paper,
            is_live: false,
            base_currency: acct.base_currency.code().to_owned(),
        });
    }

    // 1. Project orders + build Protection Keeper inputs for working exits.
    let mut protection_inputs = Vec::new();
    let mut tp_counters: HashMap<u64, usize> = HashMap::new();
    let mut sl_counters: HashMap<u64, usize> = HashMap::new();

    for order in &snapshot.orders {
        let acct = acct_map.get(&order.account_id).copied();
        let account_id = paper_account_id(order.account_id);
        let account_label = acct.map_or("Paper", |a| a.name.as_str()).to_owned();
        let ccy = order.instrument.money_currency();
        let side = map_paper_side(order.side);
        let status = map_paper_status(order.status, order.stop_triggered);
        let (role, role_badge) = map_paper_role(order, &mut tp_counters, &mut sl_counters);
        let order_type = map_paper_order_type(order.kind);
        let oca_group = order.oco_group_id.map(|id| format!("paper-oco-{id}"));
        let parent_id = order.parent_order_id.map(|id| format!("paper-ord-{id}"));

        let row = OrderRow {
            id: format!("paper-ord-{}", order.id),
            origin: TradingOrigin::Paper,
            account_id: account_id.clone(),
            account_label,
            underlying: paper_underlying(&order.instrument),
            instrument_key: order.instrument.key.clone(),
            symbol: order.instrument.written(),
            display_name: order.instrument.display_name.clone(),
            side,
            role,
            role_badge,
            order_type: order_type.to_owned(),
            filled_qty: order.filled_quantity,
            total_qty: order.original_quantity,
            limit_price: order.limit_price.and_then(finite),
            stop_price: order.stop_price.and_then(finite),
            avg_fill_price: order.average_fill_price.and_then(finite),
            tif: map_paper_tif(order.time_in_force).to_owned(),
            outside_rth: matches!(order.instrument.asset_class, PaperAssetClass::Crypto | PaperAssetClass::Forex),
            status,
            is_external_ro: false,
            source_tag: None,
            timestamp_ms: order.updated_at.max(order.created_at),
            parent_id,
            oca_group: oca_group.clone(),
            currency: ccy,
            reason: order.rejection_reason.clone(),
        };

        if status.is_working() {
            let is_stop = matches!(
                order.role,
                PaperOrderRole::StopLoss
            ) || matches!(order.kind, PaperOrderType::Stop | PaperOrderType::StopLimit);
            let is_exit = order.role != PaperOrderRole::Entry || is_stop;
            protection_inputs.push(ProtectionOrderInput {
                origin: TradingOrigin::Paper,
                account_id,
                instrument_key: order.instrument.key.clone(),
                side,
                remaining_qty: row.remaining_qty(),
                is_protective_stop: is_stop,
                is_closing_exit: is_exit,
                outside_rth: row.outside_rth,
                pending_cancel: matches!(order.status, PaperOrderStatus::PendingCancel),
                oca_group,
            });
        }

        out.orders.push(row);
    }

    // 2. Project open positions with Protection Keeper.
    for pos in &snapshot.positions {
        if !pos.signed_quantity.is_finite() || pos.signed_quantity.abs() <= 1e-6 {
            continue;
        }
        let acct = acct_map.get(&pos.account_id).copied();
        let account_id = paper_account_id(pos.account_id);
        let account_label = acct.map_or("Paper", |a| a.name.as_str()).to_owned();
        let base_currency = acct
            .map_or("USD", |a| a.base_currency.code())
            .to_owned();
        let ccy = pos.instrument.money_currency();
        let asset_kind = classify_paper_asset(&pos.instrument);
        let underlying = paper_underlying(&pos.instrument);

        let (last_price, change_pct) = resolve_paper_mark(pos, snapshot, market_quotes, asset_kind);
        let mult = pos.instrument.contract_multiplier.max(1.0);
        let cost_basis = finite(pos.average_entry_price * pos.signed_quantity.abs() * mult);
        let market_value = last_price.and_then(|p| finite(p * pos.signed_quantity * mult));
        let unrealized_pnl = last_price.and_then(|p| {
            finite((p - pos.average_entry_price) * pos.signed_quantity * mult)
        });
        let unrealized_pct = match (unrealized_pnl, cost_basis) {
            (Some(unr), Some(cost)) if cost.abs() > 1e-9 => finite(unr / cost.abs() * 100.0),
            _ => None,
        };
        let realized_pnl = finite(pos.realized_gross_pnl - pos.commissions)
            .filter(|&v| v.abs() > 1e-9 || pos.realized_gross_pnl.abs() > 1e-9);

        let protection = evaluate_protection(
            TradingOrigin::Paper,
            &account_id,
            &pos.instrument.key,
            pos.signed_quantity,
            &protection_inputs,
        );

        out.positions.push(PositionRow {
            id: format!("paper-pos-{}-{}", pos.account_id, pos.instrument.key),
            origin: TradingOrigin::Paper,
            account_id,
            account_label,
            underlying,
            instrument_key: pos.instrument.key.clone(),
            symbol: pos.instrument.written(),
            display_name: pos.instrument.display_name.clone(),
            exchange: pos.instrument.source.display_name().to_owned(),
            asset_kind,
            currency: ccy.clone(),
            base_currency: base_currency.clone(),
            fx_rate_to_base: ccy.eq_ignore_ascii_case(&base_currency).then_some(1.0),
            signed_qty: pos.signed_quantity,
            multiplier: mult,
            avg_price: pos.average_entry_price,
            last_price,
            change_pct,
            daily_pnl: unrealized_pnl,
            unrealized_pnl,
            unrealized_pct,
            realized_pnl,
            market_value,
            cost_basis,
            is_delayed: false,
            is_canadian: false,
            protection,
        });
    }

    // 3. Project trades from Paper fills, matching realized P&L from closed_trades by
    //    `(account_id, instrument.key, exit_timestamp)`.
    let mut closed_pnl: HashMap<(u64, &str, i64), f64> = HashMap::new();
    for ct in &snapshot.closed_trades {
        *closed_pnl
            .entry((ct.account_id, ct.instrument.key.as_str(), ct.exit_timestamp))
            .or_insert(0.0) += ct.net_pnl();
    }
    let order_types: HashMap<u64, &'static str> = snapshot
        .orders
        .iter()
        .map(|o| (o.id, map_paper_order_type(o.kind)))
        .collect();

    for fill in &snapshot.fills {
        let acct = acct_map.get(&fill.account_id).copied();
        let account_id = paper_account_id(fill.account_id);
        let account_label = acct.map_or("Paper", |a| a.name.as_str()).to_owned();
        let realized = closed_pnl
            .remove(&(fill.account_id, fill.instrument.key.as_str(), fill.timestamp))
            .and_then(finite);
        let comm = finite(fill.commission).map(|c| -c.abs());
        out.trades.push(TradeRow {
            id: format!("paper-fill-{}", fill.id),
            origin: TradingOrigin::Paper,
            account_id,
            account_label,
            underlying: paper_underlying(&fill.instrument),
            instrument_key: fill.instrument.key.clone(),
            symbol: fill.instrument.written(),
            display_name: fill.instrument.display_name.clone(),
            action: match fill.side {
                PaperOrderSide::Buy => TradeActionKind::Bought,
                PaperOrderSide::Sell => TradeActionKind::Sold,
            },
            qty: fill.quantity,
            price: fill.price,
            currency: fill.instrument.money_currency(),
            exchange: fill.instrument.source.display_name().to_owned(),
            order_type: (*order_types.get(&fill.order_id).unwrap_or(&"MKT")).to_owned(),
            sec_type: paper_sec_type(&fill.instrument).to_owned(),
            commission: comm,
            realized_pnl: realized,
            timestamp_ms: fill.timestamp,
            day_key: fill.timestamp.div_euclid(DAY_MS),
            combo_group: None,
            is_combo_summary: false,
        });
    }

    // 4. Project per-account Paper balances.
    for acct in &snapshot.accounts {
        let account_id = paper_account_id(acct.id);
        let ccy = acct.base_currency.code().to_owned();
        let mut unrealized = 0.0_f64;
        let mut gross_pos = 0.0_f64;
        let mut stock_val = 0.0_f64;
        let mut opt_val = 0.0_f64;
        let mut fut_val = 0.0_f64;
        let mut pos_margin = 0.0_f64;

        for pos in &snapshot.positions {
            if pos.account_id != acct.id || !pos.signed_quantity.is_finite() {
                continue;
            }
            let asset_kind = classify_paper_asset(&pos.instrument);
            let (mark_opt, _) = resolve_paper_mark(pos, snapshot, market_quotes, asset_kind);
            let mark = mark_opt.unwrap_or(pos.average_entry_price);
            let mult = pos.instrument.contract_multiplier.max(1.0);
            let unr = (mark - pos.average_entry_price) * pos.signed_quantity * mult;
            if unr.is_finite() {
                unrealized += unr;
            }
            let notional = mark * pos.signed_quantity.abs() * mult;
            if notional.is_finite() {
                gross_pos += notional;
                match asset_kind {
                    PositionAssetKind::Option => opt_val += mark * pos.signed_quantity * mult,
                    PositionAssetKind::Future => fut_val += unr,
                    _ => stock_val += mark * pos.signed_quantity * mult,
                }
            }
            let lev = acct
                .settings
                .leverage
                .leverage(pos.instrument.asset_class)
                .max(1.0);
            let margin = notional / lev;
            if margin.is_finite() {
                pos_margin += margin;
            }
        }

        let orders_margin: f64 = snapshot
            .orders
            .iter()
            .filter(|o| o.account_id == acct.id && o.status.is_working())
            .filter_map(|o| finite(o.reserved_margin))
            .sum();

        let total_margin = pos_margin + orders_margin;
        let equity = acct.cash_balance + unrealized;
        let available = (equity - total_margin).max(0.0);
        let max_lev = acct.settings.leverage.stocks.max(1.0);
        let buying_power = available * max_lev;
        let cushion_pct = compute_cushion_pct(Some(available), Some(equity));

        out.balances.push(AccountBalances {
            account_id,
            account_label: acct.name.clone(),
            origin: TradingOrigin::Paper,
            is_live: false,
            base_currency: ccy.clone(),
            updated_ms: Some(now_ms),
            pnl_updated_ms: Some(now_ms),
            resetting: false,
            net_liquidation: BalanceMoney::new(equity, &ccy),
            net_liq_uncertainty: None,
            equity_with_loan: BalanceMoney::new(equity, &ccy),
            gross_position_value: BalanceMoney::new(gross_pos, &ccy),
            total_cash: BalanceMoney::new(acct.cash_balance, &ccy),
            settled_cash: BalanceMoney::new(acct.cash_balance, &ccy),
            unsettled_cash: BalanceMoney::new(0.0, &ccy),
            month_interest: None,
            accrued_dividends: None,
            pending_card_charges: None,
            initial_margin: MarginOutlook {
                current: BalanceMoney::new(total_margin, &ccy),
                ..MarginOutlook::default()
            },
            maintenance_margin: MarginOutlook {
                current: BalanceMoney::new(pos_margin, &ccy),
                ..MarginOutlook::default()
            },
            look_ahead_next_change_ms: None,
            available_funds: MarginOutlook {
                current: BalanceMoney::new(available, &ccy),
                ..MarginOutlook::default()
            },
            excess_liquidity: MarginOutlook {
                current: BalanceMoney::new(available, &ccy),
                ..MarginOutlook::default()
            },
            buying_power: BalanceMoney::new(buying_power, &ccy),
            margin_cushion_pct: cushion_pct,
            currencies: vec![CurrencyBalanceRow {
                currency: ccy,
                total_cash: finite(acct.cash_balance),
                settled_cash: finite(acct.cash_balance),
                fx_cash: None,
                interest: None,
                stock: finite(stock_val),
                options: finite(opt_val),
                futures: finite(fut_val),
                future_options: None,
                net_liquidation: finite(equity),
                unrealized_pnl: finite(unrealized),
                realized_pnl: finite(acct.realized_pnl),
                fx_rate: Some(1.0),
            }],
        });
    }

    out
}

pub fn paper_account_id(id: u64) -> String {
    format!("paper:{id}")
}

fn map_paper_side(side: PaperOrderSide) -> OrderSide {
    match side {
        PaperOrderSide::Buy => OrderSide::Buy,
        PaperOrderSide::Sell => OrderSide::Sell,
    }
}

fn map_paper_status(status: PaperOrderStatus, stop_triggered: bool) -> OrderStatusKind {
    match status {
        PaperOrderStatus::PendingSubmission | PaperOrderStatus::Working => {
            if stop_triggered {
                OrderStatusKind::TriggeredUnfilled
            } else {
                OrderStatusKind::Working
            }
        }
        PaperOrderStatus::PartiallyFilled => OrderStatusKind::PartlyFilled,
        PaperOrderStatus::Filled => OrderStatusKind::Filled,
        PaperOrderStatus::PendingCancel => OrderStatusKind::PendingCancel,
        PaperOrderStatus::Canceled | PaperOrderStatus::Expired => OrderStatusKind::Cancelled,
        PaperOrderStatus::Rejected => OrderStatusKind::Rejected,
    }
}

fn map_paper_role(
    order: &PaperOrder,
    tp_counters: &mut HashMap<u64, usize>,
    sl_counters: &mut HashMap<u64, usize>,
) -> (OrderRoleKind, String) {
    let parent_key = order.parent_order_id.unwrap_or(order.id);
    match order.role {
        PaperOrderRole::Entry => {
            let has_exits = order.take_profit.is_some() || order.stop_loss.is_some();
            if has_exits {
                (OrderRoleKind::Entry, "Entry".to_owned())
            } else {
                (OrderRoleKind::Standalone, String::new())
            }
        }
        PaperOrderRole::TakeProfit => {
            let n = tp_counters.entry(parent_key).or_insert(0);
            *n += 1;
            (OrderRoleKind::TakeProfit, format!("TP{n}"))
        }
        PaperOrderRole::StopLoss => {
            let n = sl_counters.entry(parent_key).or_insert(0);
            *n += 1;
            (OrderRoleKind::StopLoss, format!("SL{n}"))
        }
    }
}

fn map_paper_order_type(kind: PaperOrderType) -> &'static str {
    match kind {
        PaperOrderType::Market => "MKT",
        PaperOrderType::Limit => "LMT",
        PaperOrderType::Stop => "STP",
        PaperOrderType::StopLimit => "STP-LMT",
    }
}

fn map_paper_tif(tif: PaperTimeInForce) -> &'static str {
    match tif {
        PaperTimeInForce::Day => "DAY",
        PaperTimeInForce::GoodTilCanceled => "GTC",
    }
}

fn classify_paper_asset(inst: &PaperInstrument) -> PositionAssetKind {
    if inst.source.option(&inst.symbol).is_some() || option::parse(&inst.symbol).is_some() {
        return PositionAssetKind::Option;
    }
    match inst.asset_class {
        PaperAssetClass::Stock => PositionAssetKind::Stock,
        PaperAssetClass::Futures => PositionAssetKind::Future,
        PaperAssetClass::Crypto => PositionAssetKind::Crypto,
        PaperAssetClass::Forex => PositionAssetKind::Forex,
        PaperAssetClass::Prediction => PositionAssetKind::Other,
    }
}

fn paper_sec_type(inst: &PaperInstrument) -> &'static str {
    match classify_paper_asset(inst) {
        PositionAssetKind::Stock => "STK",
        PositionAssetKind::Option => "OPT",
        PositionAssetKind::Future => "FUT",
        PositionAssetKind::Crypto => "CRYPTO",
        PositionAssetKind::Forex => "CASH",
        PositionAssetKind::Other => "OTHER",
    }
}

fn paper_underlying(inst: &PaperInstrument) -> String {
    if let Some(occ) = inst
        .source
        .option(&inst.symbol)
        .or_else(|| option::parse(&inst.symbol))
    {
        return occ.root.to_ascii_uppercase();
    }
    normalize_underlying(&inst.written())
}

fn resolve_paper_mark(
    pos: &PaperPosition,
    snapshot: &PaperTradingSnapshot,
    market_quotes: &MarketQuoteMarks,
    asset_kind: PositionAssetKind,
) -> (Option<f64>, Option<f64>) {
    if let Some(q) = snapshot.quotes.get(&pos.instrument.key) {
        let mark = match (q.bid, q.ask) {
            (Some(b), Some(a)) if b.is_finite() && a.is_finite() && b > 0.0 && a > 0.0 => {
                Some((b + a) * 0.5)
            }
            _ => q.last.filter(|p| p.is_finite() && *p >= 0.0),
        };
        if let Some(m) = mark {
            let chg = market_quotes
                .get(&pos.instrument.key)
                .or_else(|| {
                    (!asset_kind.is_option())
                        .then(|| market_quotes.get(&paper_underlying(&pos.instrument)))
                        .flatten()
                })
                .and_then(|(_, c)| *c);
            return (Some(m), chg);
        }
    }
    if let Some(&(last, chg)) = market_quotes.get(&pos.instrument.key)
        && last.is_some_and(|p| p.is_finite() && p >= 0.0)
    {
        return (last, chg);
    }
    // Never fall back to underlying stock quote for an option contract.
    if !asset_kind.is_option()
        && let Some(&(last, chg)) = market_quotes.get(&paper_underlying(&pos.instrument))
        && last.is_some_and(|p| p.is_finite() && p >= 0.0)
    {
        return (last, chg);
    }
    (None, None)
}
