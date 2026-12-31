//! Pure domain types, period filtering, day grouping, combo collapsing, and Summary view for
//! `PanelKind::Trades`.

use super::{DAY_MS, TradingOrigin, finite, finite_opt};
use crate::i18n::{datetime, tr};
use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Time period filter for `PanelKind::Trades`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TradePeriod {
    Today,
    Days7,
    Mtd,
    Month1,
    Month3,
    Ytd,
    #[default]
    All,
}

impl TradePeriod {
    pub const ALL: [Self; 7] = [
        Self::Today,
        Self::Days7,
        Self::Mtd,
        Self::Month1,
        Self::Month3,
        Self::Ytd,
        Self::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => tr!("Today"),
            Self::Days7 => tr!("7D"),
            Self::Mtd => tr!("MTD"),
            Self::Month1 => tr!("1M"),
            Self::Month3 => tr!("3M"),
            Self::Ytd => tr!("YTD"),
            Self::All => tr!("All"),
        }
    }

    /// Inclusive UTC start timestamp (epoch ms) for this period relative to `now_ms`.
    pub fn start_ms(self, now_ms: i64) -> i64 {
        let today = now_ms.div_euclid(DAY_MS);
        let (year, month, _) = civil_from_days(today);
        match self {
            Self::Today => today * DAY_MS,
            Self::Days7 => (today - 6) * DAY_MS,
            Self::Mtd => days_from_civil(year, month, 1) * DAY_MS,
            Self::Month1 => (today - 29) * DAY_MS,
            Self::Month3 => (today - 89) * DAY_MS,
            Self::Ytd => days_from_civil(year, 1, 1) * DAY_MS,
            Self::All => i64::MIN,
        }
    }
}

/// Execution action label.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeActionKind {
    #[default]
    Bought,
    Sold,
    Expired,
    Assigned,
    Exercised,
    DividendReinvested,
}

impl TradeActionKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bought => tr!("Bought"),
            Self::Sold => tr!("Sold"),
            Self::Expired => tr!("Expired"),
            Self::Assigned => tr!("Assigned"),
            Self::Exercised => tr!("Exercised"),
            Self::DividendReinvested => tr!("DRIP"),
        }
    }

    pub fn short_code(self) -> &'static str {
        match self {
            Self::Bought => "B",
            Self::Sold => "S",
            Self::Expired => "EXP",
            Self::Assigned => "ASN",
            Self::Exercised => "EXR",
            Self::DividendReinvested => "DRIP",
        }
    }
}

/// Persisted filter choices for `PanelKind::Trades`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct TradesFilter {
    pub period: TradePeriod,
    pub account: Option<String>,
    pub summary_view: bool,
}

/// One execution row from Paper Trading or read-only IBKR (live fills + stored history).
#[derive(Clone, Debug, PartialEq)]
pub struct TradeRow {
    pub id: String,
    pub origin: TradingOrigin,
    pub account_id: String,
    pub account_label: String,
    pub underlying: String,
    pub instrument_key: String,
    pub symbol: String,
    pub display_name: String,
    pub action: TradeActionKind,
    pub qty: f64,
    pub price: f64,
    pub currency: String,
    pub exchange: String,
    pub order_type: String,
    pub sec_type: String,
    /// `None` while commission is pending; signed negative when cost (`-1.30`).
    pub commission: Option<f64>,
    /// `None` when unset or opening trade — never faked as `$0`.
    pub realized_pnl: Option<f64>,
    pub timestamp_ms: i64,
    /// Civil day index (`timestamp_ms.div_euclid(DAY_MS)`).
    pub day_key: i64,
    /// Optional combo group identifier (e.g. IBKR `perm_id` shared by >=2 legs).
    pub combo_group: Option<String>,
    pub is_combo_summary: bool,
}

/// Aggregate KPIs displayed in the Trades Period Summary Strip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TradesPeriodSummary {
    pub trade_count: usize,
    pub buy_count: usize,
    pub sell_count: usize,
    pub total_commission: f64,
    pub pending_commission_count: usize,
    /// `None` when no trades have realized P&L figures (never fakes `$0` on unset data).
    pub total_realized_pnl: Option<f64>,
    pub currency: String,
}

/// One flattened item inside the single virtualized Trades scrolling list (`ScrollArea::show_rows`).
#[derive(Clone, Debug, PartialEq)]
pub enum TradeListItem {
    DayHeader {
        day_key: i64,
        date_label: String,
        trade_count: usize,
        realized_pnl: Option<f64>,
        currency: String,
        expanded: bool,
    },
    ComboParent {
        combo_id: String,
        underlying: String,
        label: String,
        timestamp_ms: i64,
        leg_count: usize,
        net_price: f64,
        commission: Option<f64>,
        realized_pnl: Option<f64>,
        currency: String,
        expanded: bool,
    },
    Execution {
        row: TradeRow,
        indent: usize,
    },
    SummaryRow {
        day_key: i64,
        account_label: String,
        origin: TradingOrigin,
        underlying: String,
        symbol: String,
        display_name: String,
        bought_qty: f64,
        sold_qty: f64,
        vwap: f64,
        trade_count: usize,
        commission: Option<f64>,
        realized_pnl: Option<f64>,
        currency: String,
    },
}

/// Filters trades by period, account, and search query, then computes both the Period Summary
/// Strip and the flattened virtualized list items (collapsible day headers + combo parent rows or
/// Summary view rows).
pub fn build_trades_list(
    trades: &[TradeRow],
    filter: &TradesFilter,
    query: &str,
    now_ms: i64,
    collapsed_days: &BTreeSet<i64>,
    expanded_combos: &BTreeSet<String>,
) -> (TradesPeriodSummary, Vec<TradeListItem>) {
    let start_ms = filter.period.start_ms(now_ms);
    let q = query.trim().to_ascii_uppercase();

    let mut matched: Vec<&TradeRow> = trades
        .iter()
        .filter(|t| !t.is_combo_summary)
        .filter(|t| t.timestamp_ms >= start_ms)
        .filter(|t| {
            if let Some(acct) = filter.account.as_deref()
                && t.account_id != acct
            {
                return false;
            }
            if !q.is_empty() {
                let hit = t.symbol.to_ascii_uppercase().contains(&q)
                    || t.underlying.to_ascii_uppercase().contains(&q)
                    || t.display_name.to_ascii_uppercase().contains(&q)
                    || t.exchange.to_ascii_uppercase().contains(&q)
                    || t.sec_type.to_ascii_uppercase().contains(&q);
                if !hit {
                    return false;
                }
            }
            true
        })
        .collect();

    matched.sort_by(|a, b| {
        b.timestamp_ms
            .cmp(&a.timestamp_ms)
            .then_with(|| a.id.cmp(&b.id))
    });

    // Compute Period Summary Strip.
    let mut summary = TradesPeriodSummary {
        currency: matched
            .first()
            .map(|t| t.currency.clone())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| "USD".to_owned()),
        ..TradesPeriodSummary::default()
    };
    let mut realized_sum = 0.0_f64;
    let mut any_realized = false;

    // Group trades by day descending (negated key in BTreeMap).
    let mut by_day: BTreeMap<i64, Vec<&TradeRow>> = BTreeMap::new();
    for trade in &matched {
        by_day.entry(trade.day_key).or_default().push(trade);
        if let Some(c) = finite_opt(trade.commission) {
            summary.total_commission += c;
        } else {
            summary.pending_commission_count += 1;
        }
        if let Some(r) = finite_opt(trade.realized_pnl) {
            realized_sum += r;
            any_realized = true;
        }
    }
    summary.total_realized_pnl = any_realized.then_some(realized_sum);

    // Count combos once in summary trade count, matching design spec ("counted once in totals").
    let mut seen_combos: BTreeSet<(i64, &str)> = BTreeSet::new();
    for trade in &matched {
        if let Some(cg) = trade.combo_group.as_deref()
            && is_multi_leg_combo(&matched, trade.day_key, cg)
        {
            if !seen_combos.insert((trade.day_key, cg)) {
                continue;
            }
        }
        summary.trade_count += 1;
        match trade.action {
            TradeActionKind::Bought | TradeActionKind::DividendReinvested => {
                summary.buy_count += 1;
            }
            TradeActionKind::Sold => summary.sell_count += 1,
            _ => {}
        }
    }

    let mut items = Vec::new();
    // Iterate days newest-first.
    for (&day_key, day_trades) in by_day.iter().rev() {
        let day_currency = day_trades
            .first()
            .map(|t| t.currency.clone())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| "USD".to_owned());
        let mut day_realized = 0.0_f64;
        let mut any_day_realized = false;
        let mut day_trade_count = 0usize;
        let mut day_seen_combos: BTreeSet<&str> = BTreeSet::new();
        for t in day_trades {
            if let Some(r) = finite_opt(t.realized_pnl) {
                day_realized += r;
                any_day_realized = true;
            }
            if let Some(cg) = t.combo_group.as_deref()
                && is_multi_leg_combo(day_trades, day_key, cg)
            {
                if day_seen_combos.insert(cg) {
                    day_trade_count += 1;
                }
            } else {
                day_trade_count += 1;
            }
        }

        let expanded = !collapsed_days.contains(&day_key);
        let date_label = format_day_label(day_key);
        items.push(TradeListItem::DayHeader {
            day_key,
            date_label,
            trade_count: day_trade_count,
            realized_pnl: any_day_realized.then_some(day_realized),
            currency: day_currency,
            expanded,
        });

        if !expanded {
            continue;
        }

        if filter.summary_view {
            append_summary_rows(day_key, day_trades, &mut items);
        } else {
            append_execution_rows(day_key, day_trades, expanded_combos, &mut items);
        }
    }

    (summary, items)
}

/// Returns `true` only when `combo_group` spans ≥2 **distinct** instruments on `day_key`.
/// Single-instrument partial fills of one IBKR order share `perm_id`, so checking distinct
/// `instrument_key`s guarantees partial fills are never misclassified as a multi-leg combo.
fn is_multi_leg_combo(rows: &[&TradeRow], day_key: i64, combo_group: &str) -> bool {
    let mut first_inst: Option<&str> = None;
    for r in rows {
        if r.day_key == day_key && r.combo_group.as_deref() == Some(combo_group) {
            match first_inst {
                None => first_inst = Some(r.instrument_key.as_str()),
                Some(prev) if prev != r.instrument_key.as_str() => return true,
                Some(_) => {}
            }
        }
    }
    false
}

fn append_execution_rows(
    day_key: i64,
    day_trades: &[&TradeRow],
    expanded_combos: &BTreeSet<String>,
    items: &mut Vec<TradeListItem>,
) {
    let mut emitted_combos: BTreeSet<&str> = BTreeSet::new();

    for trade in day_trades {
        if let Some(cg) = trade.combo_group.as_deref()
            && is_multi_leg_combo(day_trades, day_key, cg)
        {
            if !emitted_combos.insert(cg) {
                continue;
            }
            let legs: Vec<&TradeRow> = day_trades
                .iter()
                .copied()
                .filter(|r| r.combo_group.as_deref() == Some(cg))
                .collect();
            let combo_id = format!("{day_key}:{cg}");
            let expanded = expanded_combos.contains(&combo_id);
            let mut comm_sum = 0.0_f64;
            let mut any_comm = false;
            let mut pnl_sum = 0.0_f64;
            let mut any_pnl = false;
            let mut net_px = 0.0_f64;
            for leg in &legs {
                if let Some(c) = finite_opt(leg.commission) {
                    comm_sum += c;
                    any_comm = true;
                }
                if let Some(r) = finite_opt(leg.realized_pnl) {
                    pnl_sum += r;
                    any_pnl = true;
                }
                if let Some(p) = finite(leg.price) {
                    match leg.action {
                        TradeActionKind::Sold => net_px += p,
                        TradeActionKind::Bought => net_px -= p,
                        _ => {}
                    }
                }
            }
            let first = legs[0];
            items.push(TradeListItem::ComboParent {
                combo_id: combo_id.clone(),
                underlying: first.underlying.clone(),
                label: format!("{} Combo", first.underlying),
                timestamp_ms: first.timestamp_ms,
                leg_count: legs.len(),
                net_price: net_px,
                commission: any_comm.then_some(comm_sum),
                realized_pnl: any_pnl.then_some(pnl_sum),
                currency: first.currency.clone(),
                expanded,
            });
            if expanded {
                for leg in legs {
                    items.push(TradeListItem::Execution {
                        row: leg.clone(),
                        indent: 1,
                    });
                }
            }
        } else {
            items.push(TradeListItem::Execution {
                row: (*trade).clone(),
                indent: 0,
            });
        }
    }
}

fn append_summary_rows(day_key: i64, day_trades: &[&TradeRow], items: &mut Vec<TradeListItem>) {
    // Group by `(account_id, instrument_key)` on that day.
    let mut grouped: BTreeMap<(&str, &str), Vec<&TradeRow>> = BTreeMap::new();
    for trade in day_trades {
        grouped
            .entry((trade.account_id.as_str(), trade.instrument_key.as_str()))
            .or_default()
            .push(trade);
    }

    for (_, group) in grouped {
        let first = group[0];
        let mut bought_qty = 0.0_f64;
        let mut sold_qty = 0.0_f64;
        let mut notional = 0.0_f64;
        let mut total_qty = 0.0_f64;
        let mut comm_sum = 0.0_f64;
        let mut any_comm = false;
        let mut pnl_sum = 0.0_f64;
        let mut any_pnl = false;

        for t in &group {
            let qty = finite(t.qty).unwrap_or(0.0).abs();
            match t.action {
                TradeActionKind::Bought | TradeActionKind::DividendReinvested => bought_qty += qty,
                TradeActionKind::Sold => sold_qty += qty,
                _ => {}
            }
            if qty > 0.0
                && let Some(px) = finite(t.price)
            {
                notional += qty * px;
                total_qty += qty;
            }
            if let Some(c) = finite_opt(t.commission) {
                comm_sum += c;
                any_comm = true;
            }
            if let Some(r) = finite_opt(t.realized_pnl) {
                pnl_sum += r;
                any_pnl = true;
            }
        }
        let vwap = if total_qty > 1e-9 {
            notional / total_qty
        } else {
            finite(first.price).unwrap_or(f64::NAN)
        };
        items.push(TradeListItem::SummaryRow {
            day_key,
            account_label: first.account_label.clone(),
            origin: first.origin,
            underlying: first.underlying.clone(),
            symbol: first.symbol.clone(),
            display_name: first.display_name.clone(),
            bought_qty,
            sold_qty,
            vwap,
            trade_count: group.len(),
            commission: any_comm.then_some(comm_sum),
            realized_pnl: any_pnl.then_some(pnl_sum),
            currency: first.currency.clone(),
        });
    }
}

fn format_day_label(day_key: i64) -> String {
    let (year, month, day) = civil_from_days(day_key);
    datetime::date(year, month, day)
}
