//! Pure domain types, sorting, option grouping, currency display, and pagination for
//! `PanelKind::Positions`.

use super::{
    ProtectionSummary, TradingOrigin, finite, finite_opt,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Page sizes offered in `Pages` view mode.
pub const PAGE_SIZES: [usize; 3] = [10, 25, 50];

/// Asset classification for grouping options under their underlying and rendering tags.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionAssetKind {
    #[default]
    Stock,
    Option,
    Future,
    Crypto,
    Forex,
    Other,
}

impl PositionAssetKind {
    pub const fn is_option(self) -> bool {
        matches!(self, Self::Option)
    }
}

/// Sortable columns of the Positions table.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionSortCol {
    #[default]
    Symbol,
    Quantity,
    Stop,
    Last,
    ChangePct,
    AvgPrice,
    DailyPnl,
    UnrealizedPnl,
    RealizedPnl,
    MarketValue,
}

/// Persisted filter and view preferences for `PanelKind::Positions`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct PositionsFilter {
    /// `None` = All accounts; `Some(id)` = filter to that account.
    pub account: Option<String>,
    /// `false` = Scroll mode; `true` = Pages mode.
    pub paged: bool,
    /// Number of rows per page when `paged == true` (10, 25, or 50).
    pub page_size: usize,
    /// `false` = Native currency; `true` = Base account currency.
    pub in_base_ccy: bool,
    /// Group option positions under their underlying row.
    pub group_options: bool,
    pub sort_col: PositionSortCol,
    pub sort_asc: bool,
}

impl Default for PositionsFilter {
    fn default() -> Self {
        Self {
            account: None,
            paged: false,
            page_size: 25,
            in_base_ccy: false,
            group_options: false,
            sort_col: PositionSortCol::Symbol,
            sort_asc: true,
        }
    }
}

impl PositionsFilter {
    pub fn clamped_page_size(&self) -> usize {
        if PAGE_SIZES.contains(&self.page_size) {
            self.page_size
        } else {
            25
        }
    }
}

/// One open position row from either Paper Trading or read-only IBKR.
#[derive(Clone, Debug, PartialEq)]
pub struct PositionRow {
    pub id: String,
    pub origin: TradingOrigin,
    pub account_id: String,
    pub account_label: String,
    pub underlying: String,
    pub instrument_key: String,
    pub symbol: String,
    pub display_name: String,
    pub exchange: String,
    pub asset_kind: PositionAssetKind,
    pub currency: String,
    pub base_currency: String,
    /// Conversion rate from `currency` to `base_currency` (1.0 when same currency).
    pub fx_rate_to_base: Option<f64>,
    pub signed_qty: f64,
    pub multiplier: f64,
    pub avg_price: f64,
    pub last_price: Option<f64>,
    pub change_pct: Option<f64>,
    pub daily_pnl: Option<f64>,
    pub unrealized_pnl: Option<f64>,
    pub unrealized_pct: Option<f64>,
    /// Unset (`None`) renders as `—` — never faked as `$0`.
    pub realized_pnl: Option<f64>,
    pub market_value: Option<f64>,
    pub cost_basis: Option<f64>,
    pub is_delayed: bool,
    pub is_canadian: bool,
    pub protection: ProtectionSummary,
}

impl PositionRow {
    /// Converts a native-currency money amount into display currency (`Native` or `Base`).
    /// Never fakes a 1:1 conversion when an FX rate is missing for a foreign currency.
    pub fn display_money(&self, native_amount: Option<f64>, in_base: bool) -> (Option<f64>, &str) {
        let clean = finite_opt(native_amount);
        if !in_base || self.currency.eq_ignore_ascii_case(&self.base_currency) {
            return (clean, &self.currency);
        }
        match (clean, finite_opt(self.fx_rate_to_base).filter(|&r| r > 0.0)) {
            (Some(val), Some(rate)) => (finite(val * rate), &self.base_currency),
            _ => (None, &self.base_currency),
        }
    }

    pub fn display_currency(&self, in_base: bool) -> &str {
        if in_base && !self.base_currency.is_empty() {
            &self.base_currency
        } else {
            &self.currency
        }
    }
}

/// One row in the rendered Positions list, optionally indented under an underlying option group.
#[derive(Clone, Debug)]
pub enum PositionDisplayRow<'a> {
    GroupHeader {
        underlying: String,
        option_count: usize,
        total_unrealized: Option<f64>,
        currency: String,
    },
    Position {
        row: &'a PositionRow,
        indent: usize,
    },
}

/// Summary counts for the Positions footer / Protection Keeper alert strip.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PositionsSummary {
    pub total_positions: usize,
    pub unprotected_count: usize,
    pub partial_count: usize,
    pub over_allocated_count: usize,
    pub protected_count: usize,
}

impl PositionsSummary {
    pub fn of<'a>(rows: impl IntoIterator<Item = &'a PositionRow>) -> Self {
        let mut s = Self::default();
        for row in rows {
            s.total_positions += 1;
            match row.protection.state {
                super::ProtectionState::Protected | super::ProtectionState::RthOnly => {
                    s.protected_count += 1;
                }
                super::ProtectionState::Partial => s.partial_count += 1,
                super::ProtectionState::NoStop => s.unprotected_count += 1,
                super::ProtectionState::OverAllocated => s.over_allocated_count += 1,
            }
        }
        s
    }
}

/// Filters, sorts across the entire list, optionally groups options under their underlying, and
/// returns the ordered display list.
pub fn build_display_rows<'a>(
    rows: &'a [PositionRow],
    filter: &PositionsFilter,
    query: &str,
) -> Vec<PositionDisplayRow<'a>> {
    let q = query.trim().to_ascii_uppercase();
    let mut matched: Vec<&'a PositionRow> = rows
        .iter()
        .filter(|row| {
            if let Some(acct) = filter.account.as_deref()
                && row.account_id != acct
            {
                return false;
            }
            if !q.is_empty() {
                let hit = row.symbol.to_ascii_uppercase().contains(&q)
                    || row.underlying.to_ascii_uppercase().contains(&q)
                    || row.display_name.to_ascii_uppercase().contains(&q)
                    || row.exchange.to_ascii_uppercase().contains(&q);
                if !hit {
                    return false;
                }
            }
            true
        })
        .collect();

    sort_positions(&mut matched, filter.sort_col, filter.sort_asc, filter.in_base_ccy);

    if !filter.group_options {
        return matched
            .into_iter()
            .map(|row| PositionDisplayRow::Position { row, indent: 0 })
            .collect();
    }

    // Group option rows under their underlying; if the underlying equity/future is also held,
    // place its options directly beneath it; otherwise emit a synthetic group header.
    let mut non_options: Vec<&'a PositionRow> = Vec::new();
    let mut options_by_und: BTreeMap<String, Vec<&'a PositionRow>> = BTreeMap::new();
    for row in matched {
        if row.asset_kind.is_option() {
            options_by_und
                .entry(row.underlying.clone())
                .or_default()
                .push(row);
        } else {
            non_options.push(row);
        }
    }

    let mut out = Vec::new();
    for row in non_options {
        let und = row.underlying.clone();
        out.push(PositionDisplayRow::Position { row, indent: 0 });
        if let Some(children) = options_by_und.remove(&und) {
            for child in children {
                out.push(PositionDisplayRow::Position {
                    row: child,
                    indent: 1,
                });
            }
        }
    }
    for (und, children) in options_by_und {
        let ccy = children
            .first()
            .map(|r| r.display_currency(filter.in_base_ccy).to_owned())
            .unwrap_or_else(|| "USD".to_owned());
        let mut sum = 0.0;
        let mut any = false;
        for c in &children {
            let (val, _) = c.display_money(c.unrealized_pnl, filter.in_base_ccy);
            if let Some(v) = val {
                sum += v;
                any = true;
            }
        }
        out.push(PositionDisplayRow::GroupHeader {
            underlying: und,
            option_count: children.len(),
            total_unrealized: any.then_some(sum),
            currency: ccy,
        });
        for child in children {
            out.push(PositionDisplayRow::Position {
                row: child,
                indent: 1,
            });
        }
    }
    out
}

/// Computes pagination bounds `(clamped_page, total_pages, start_idx, end_idx)` for `total_items`.
pub fn page_bounds(total_items: usize, page: usize, page_size: usize) -> (usize, usize, usize, usize) {
    let size = page_size.max(1);
    if total_items == 0 {
        return (0, 1, 0, 0);
    }
    let total_pages = total_items.div_ceil(size);
    let clamped = page.min(total_pages.saturating_sub(1));
    let start = clamped * size;
    let end = (start + size).min(total_items);
    (clamped, total_pages, start, end)
}

fn sort_positions(
    rows: &mut [&PositionRow],
    col: PositionSortCol,
    asc: bool,
    in_base: bool,
) {
    rows.sort_by(|a, b| {
        let ord = match col {
            PositionSortCol::Symbol => a.symbol.cmp(&b.symbol).then_with(|| a.id.cmp(&b.id)),
            PositionSortCol::Quantity => cmp_opt_f64(finite(a.signed_qty), finite(b.signed_qty)),
            PositionSortCol::Stop => {
                let ra = if a.protection.held_qty > 0.0 {
                    Some(a.protection.covered_qty / a.protection.held_qty)
                } else {
                    None
                };
                let rb = if b.protection.held_qty > 0.0 {
                    Some(b.protection.covered_qty / b.protection.held_qty)
                } else {
                    None
                };
                cmp_opt_f64(ra, rb)
            }
            PositionSortCol::Last => cmp_opt_f64(finite_opt(a.last_price), finite_opt(b.last_price)),
            PositionSortCol::ChangePct => {
                cmp_opt_f64(finite_opt(a.change_pct), finite_opt(b.change_pct))
            }
            PositionSortCol::AvgPrice => cmp_opt_f64(finite(a.avg_price), finite(b.avg_price)),
            PositionSortCol::DailyPnl => cmp_opt_f64(
                a.display_money(a.daily_pnl, in_base).0,
                b.display_money(b.daily_pnl, in_base).0,
            ),
            PositionSortCol::UnrealizedPnl => cmp_opt_f64(
                a.display_money(a.unrealized_pnl, in_base).0,
                b.display_money(b.unrealized_pnl, in_base).0,
            ),
            PositionSortCol::RealizedPnl => cmp_opt_f64(
                a.display_money(a.realized_pnl, in_base).0,
                b.display_money(b.realized_pnl, in_base).0,
            ),
            PositionSortCol::MarketValue => cmp_opt_f64(
                a.display_money(a.market_value, in_base).0,
                b.display_money(b.market_value, in_base).0,
            ),
        };
        let directed = if asc { ord } else { ord.reverse() };
        directed.then_with(|| a.symbol.cmp(&b.symbol)).then_with(|| a.id.cmp(&b.id))
    });
}

fn cmp_opt_f64(a: Option<f64>, b: Option<f64>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (None, None) => std::cmp::Ordering::Equal,
    }
}
