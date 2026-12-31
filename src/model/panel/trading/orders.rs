//! Pure domain types, filtering, and Exit-Plan grouping for `PanelKind::Orders`.

use super::{MISSING, TradingOrigin, finite, format_qty};
use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Direction of an order.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderSide {
    #[default]
    Buy,
    Sell,
}

impl OrderSide {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Buy => tr!("BUY"),
            Self::Sell => tr!("SELL"),
        }
    }
}

/// Top-level filter bucket for `PanelKind::Orders`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderBucket {
    #[default]
    Working,
    Completed,
    All,
}

/// Role of an order inside a bracket / exit plan.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderRoleKind {
    #[default]
    Standalone,
    Entry,
    TakeProfit,
    StopLoss,
}

/// Display status badge of an order row.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatusKind {
    #[default]
    Working,
    PartlyFilled,
    Filled,
    Cancelled,
    Rejected,
    PendingCancel,
    TriggeredUnfilled,
    ExternalRo,
    Inactive,
}

impl OrderStatusKind {
    pub const fn is_working(self) -> bool {
        matches!(
            self,
            Self::Working
                | Self::PartlyFilled
                | Self::PendingCancel
                | Self::TriggeredUnfilled
                | Self::ExternalRo
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Working => tr!("Working"),
            Self::PartlyFilled => tr!("Partly filled"),
            Self::Filled => tr!("Filled"),
            Self::Cancelled => tr!("Cancelled"),
            Self::Rejected => tr!("Rejected"),
            Self::PendingCancel => tr!("Pending cancel"),
            Self::TriggeredUnfilled => tr!("Triggered · Unfilled"),
            Self::ExternalRo => tr!("External RO"),
            Self::Inactive => tr!("Inactive"),
        }
    }
}

/// Persisted filter choices for `PanelKind::Orders`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct OrdersFilter {
    pub bucket: OrderBucket,
    pub account: Option<String>,
    pub group_plans: bool,
}

impl Default for OrdersFilter {
    fn default() -> Self {
        Self {
            bucket: OrderBucket::Working,
            account: None,
            group_plans: true,
        }
    }
}

/// One read-only order row from Paper Trading or IBKR.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderRow {
    pub id: String,
    pub origin: TradingOrigin,
    pub account_id: String,
    pub account_label: String,
    pub underlying: String,
    pub instrument_key: String,
    pub symbol: String,
    pub display_name: String,
    pub side: OrderSide,
    pub role: OrderRoleKind,
    /// Short badge such as `"Entry"`, `"TP1"`, `"SL1"`, or `""` for standalone orders.
    pub role_badge: String,
    /// Order type tag (`LMT`, `MKT`, `STP`, `STP-LMT`, `TRAIL`, etc.).
    pub order_type: String,
    pub filled_qty: f64,
    pub total_qty: f64,
    pub limit_price: Option<f64>,
    pub stop_price: Option<f64>,
    pub avg_fill_price: Option<f64>,
    pub tif: String,
    pub outside_rth: bool,
    pub status: OrderStatusKind,
    /// True when the order belongs to a read-only external IBKR connection / app.
    pub is_external_ro: bool,
    pub source_tag: Option<String>,
    pub timestamp_ms: i64,
    /// Parent order id (if this order is an attached TP/SL child).
    pub parent_id: Option<String>,
    /// Shared OCA/OCO group id pairing TP and SL legs.
    pub oca_group: Option<String>,
    pub currency: String,
    pub reason: Option<String>,
}

impl OrderRow {
    pub fn remaining_qty(&self) -> f64 {
        match (finite(self.total_qty), finite(self.filled_qty)) {
            (Some(t), Some(f)) => (t - f).max(0.0),
            (Some(t), None) => t.max(0.0),
            _ => 0.0,
        }
    }

    pub fn filled_of_total_text(&self, privacy: bool) -> String {
        if privacy {
            return super::PRIVACY_MASK.to_owned();
        }
        let Some(total) = finite(self.total_qty) else {
            return MISSING.to_owned();
        };
        let filled = finite(self.filled_qty).unwrap_or(0.0).max(0.0);
        format!("{}/{}", format_qty(filled), format_qty(total))
    }

    pub fn tif_session_text(&self) -> String {
        let tif = if self.tif.trim().is_empty() {
            "DAY"
        } else {
            self.tif.trim()
        };
        let sess = if self.outside_rth {
            tr!("Ext")
        } else {
            tr!("RTH")
        };
        format!("{tif} · {sess}")
    }
}

/// Hairline connector rendered on grouped plan rows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanBracket {
    None,
    /// Middle child in a plan (`├`).
    Branch,
    /// Last child in a plan (`└`).
    LastBranch,
}

/// Display row emitted by [`build_order_rows`].
#[derive(Clone, Debug)]
pub struct OrderDisplayRow<'a> {
    pub row: &'a OrderRow,
    pub indent: usize,
    pub bracket: PlanBracket,
}

/// Counts working vs completed orders matching the current account & search query.
pub fn count_buckets(orders: &[OrderRow], account: Option<&str>, query: &str) -> (usize, usize, usize) {
    let q = query.trim().to_ascii_uppercase();
    let mut working = 0usize;
    let mut completed = 0usize;
    for order in orders {
        if !matches_common(order, account, &q) {
            continue;
        }
        if order.status.is_working() {
            working += 1;
        } else {
            completed += 1;
        }
    }
    (working, completed, working + completed)
}

/// Filters orders by bucket/account/search and optionally groups Entry + TP/SL exit plans with
/// indented hairline brackets.
pub fn build_order_rows<'a>(
    orders: &'a [OrderRow],
    filter: &OrdersFilter,
    query: &str,
) -> Vec<OrderDisplayRow<'a>> {
    let q = query.trim().to_ascii_uppercase();
    let mut matched: Vec<&'a OrderRow> = orders
        .iter()
        .filter(|o| {
            if !matches_common(o, filter.account.as_deref(), &q) {
                return false;
            }
            match filter.bucket {
                OrderBucket::Working => o.status.is_working(),
                OrderBucket::Completed => !o.status.is_working(),
                OrderBucket::All => true,
            }
        })
        .collect();

    // Sort newest first by default so active/recent orders appear at top.
    matched.sort_by(|a, b| {
        b.timestamp_ms
            .cmp(&a.timestamp_ms)
            .then_with(|| a.symbol.cmp(&b.symbol))
            .then_with(|| a.id.cmp(&b.id))
    });

    if !filter.group_plans {
        return matched
            .into_iter()
            .map(|row| OrderDisplayRow {
                row,
                indent: 0,
                bracket: PlanBracket::None,
            })
            .collect();
    }

    // Index all visible orders by id and by parent_id / oca_group to form plan trees.
    let by_id: HashMap<&str, &'a OrderRow> = matched.iter().map(|o| (o.id.as_str(), *o)).collect();
    let mut children_by_parent: HashMap<&str, Vec<&'a OrderRow>> = HashMap::new();
    let mut by_oca: HashMap<&str, Vec<&'a OrderRow>> = HashMap::new();

    for &order in &matched {
        if let Some(pid) = order.parent_id.as_deref()
            && by_id.contains_key(pid)
            && pid != order.id.as_str()
        {
            children_by_parent.entry(pid).or_default().push(order);
        } else if let Some(oca) = order.oca_group.as_deref().filter(|g| !g.trim().is_empty()) {
            by_oca.entry(oca).or_default().push(order);
        }
    }

    let mut emitted: HashSet<&str> = HashSet::new();
    let mut out = Vec::with_capacity(matched.len());

    for &order in &matched {
        if emitted.contains(order.id.as_str()) {
            continue;
        }
        // Skip orders that will be emitted under a visible parent.
        if let Some(pid) = order.parent_id.as_deref()
            && by_id.contains_key(pid)
            && pid != order.id.as_str()
        {
            continue;
        }

        // Case 1: Entry/parent order with visible child exits.
        if let Some(mut kids) = children_by_parent.remove(order.id.as_str()) {
            emitted.insert(order.id.as_str());
            out.push(OrderDisplayRow {
                row: order,
                indent: 0,
                bracket: PlanBracket::None,
            });
            // Order TP before SL for crisp visual pairing.
            kids.sort_by_key(|k| (role_sort_rank(k.role), k.role_badge.as_str(), k.id.as_str()));
            let last_idx = kids.len().saturating_sub(1);
            for (idx, kid) in kids.into_iter().enumerate() {
                if emitted.insert(kid.id.as_str()) {
                    out.push(OrderDisplayRow {
                        row: kid,
                        indent: 1,
                        bracket: if idx == last_idx {
                            PlanBracket::LastBranch
                        } else {
                            PlanBracket::Branch
                        },
                    });
                }
            }
            continue;
        }

        // Case 2: Standalone OCA pair (e.g. TP1 + SL1 whose parent Entry already filled and is
        // filtered out of the Working tab). Show first leg at indent 0 and paired sibling(s)
        // under a hairline bracket!
        if let Some(oca) = order.oca_group.as_deref().filter(|g| !g.trim().is_empty())
            && let Some(mut siblings) = by_oca.remove(oca)
            && siblings.len() >= 2
        {
            siblings.sort_by_key(|s| (role_sort_rank(s.role), s.role_badge.as_str(), s.id.as_str()));
            let last_idx = siblings.len().saturating_sub(1);
            for (idx, leg) in siblings.into_iter().enumerate() {
                if emitted.insert(leg.id.as_str()) {
                    let (indent, bracket) = if idx == 0 {
                        (0, PlanBracket::None)
                    } else if idx == last_idx {
                        (1, PlanBracket::LastBranch)
                    } else {
                        (1, PlanBracket::Branch)
                    };
                    out.push(OrderDisplayRow {
                        row: leg,
                        indent,
                        bracket,
                    });
                }
            }
            continue;
        }

        // Case 3: Plain standalone order.
        emitted.insert(order.id.as_str());
        out.push(OrderDisplayRow {
            row: order,
            indent: 0,
            bracket: PlanBracket::None,
        });
    }

    out
}

fn role_sort_rank(role: OrderRoleKind) -> u8 {
    match role {
        OrderRoleKind::Entry => 0,
        OrderRoleKind::TakeProfit => 1,
        OrderRoleKind::StopLoss => 2,
        OrderRoleKind::Standalone => 3,
    }
}

fn matches_common(order: &OrderRow, account: Option<&str>, q_up: &str) -> bool {
    if let Some(acct) = account
        && order.account_id != acct
    {
        return false;
    }
    if !q_up.is_empty() {
        let hit = order.symbol.to_ascii_uppercase().contains(q_up)
            || order.underlying.to_ascii_uppercase().contains(q_up)
            || order.display_name.to_ascii_uppercase().contains(q_up)
            || order.order_type.to_ascii_uppercase().contains(q_up)
            || order.role_badge.to_ascii_uppercase().contains(q_up);
        if !hit {
            return false;
        }
    }
    true
}
