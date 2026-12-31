//! Pure domain model for tastytrade-style Order Chains (`PanelKind::OrderChains`).
//!
//! Groups multi-leg option, equity, futures, and crypto executions (rolls, adjustments, partial
//! closes, verticals, condors, strangles, covered calls) by underlying and chain lineage into
//! logical open or closed **Order Chains**, computing total P&L, net credit/debit average trade
//! price, current mark, cost basis, and chronological roll history.
//!
//! Strictly read-only: consumes Paper Trading snapshots and read-only IBKR fills/positions.

mod grouping;
pub mod paper;
#[cfg(test)]
mod tests;

pub use grouping::build_snapshot;

use crate::i18n::{tr, tr_n};
use serde::{Deserialize, Serialize};

/// Milliseconds in a calendar day.
pub const DAY_MS: i64 = 86_400_000;

/// Mask used for every currency and account figure when privacy mode is enabled.
pub const PRIVACY_MASK: &str = "••••";

/// Where a chain's executions and positions came from.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChainOrigin {
    Paper,
    Ibkr,
}

impl ChainOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::Paper => tr!("Paper"),
            Self::Ibkr => "IBKR",
        }
    }
}

/// Side of an execution.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeSide {
    Buy,
    Sell,
}

/// Option or underlying asset descriptor for strategy recognition and DTE calculation.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AssetType {
    Option {
        /// Epoch days (UTC civil date) of option expiration, if known.
        expiry_day: Option<i64>,
        strike: f64,
        is_call: bool,
    },
    Stock,
    Future,
    Crypto,
    Forex,
    Other,
}

impl AssetType {
    pub const fn is_option(self) -> bool {
        matches!(self, Self::Option { .. })
    }
}

/// Broker-agnostic execution record fed into the pure chain grouper.
#[derive(Clone, Debug, PartialEq)]
pub struct RawExecution {
    pub id: String,
    pub origin: ChainOrigin,
    pub account: String,
    pub underlying: String,
    pub instrument_key: String,
    pub display_symbol: String,
    pub asset: AssetType,
    pub multiplier: f64,
    pub side: TradeSide,
    pub quantity: f64,
    pub price: f64,
    pub commission: f64,
    pub realized_pnl: Option<f64>,
    pub timestamp_ms: i64,
    /// Shared order/combo identifier (e.g. IBKR `perm_id` or Paper `order_id`), when present.
    pub order_group_key: Option<String>,
}

/// Broker-agnostic open position record reconciled against replayed execution inventory.
#[derive(Clone, Debug, PartialEq)]
pub struct RawPosition {
    pub origin: ChainOrigin,
    pub account: String,
    pub underlying: String,
    pub instrument_key: String,
    pub display_symbol: String,
    pub asset: AssetType,
    pub multiplier: f64,
    pub signed_quantity: f64,
    pub avg_price: f64,
    pub mark_price: Option<f64>,
    pub unrealized_pnl: Option<f64>,
    pub opened_at_ms: i64,
}

/// Opening/closing action badge on each transaction leg.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum ChainAction {
    Bto,
    Sto,
    Btc,
    Stc,
}

impl ChainAction {
    /// Standard trading abbreviation (`BTO`, `STO`, `BTC`, `STC`).
    pub const fn code(self) -> &'static str {
        match self {
            Self::Bto => "BTO",
            Self::Sto => "STO",
            Self::Btc => "BTC",
            Self::Stc => "STC",
        }
    }

    pub const fn is_buy(self) -> bool {
        matches!(self, Self::Bto | Self::Btc)
    }

    pub const fn is_opening(self) -> bool {
        matches!(self, Self::Bto | Self::Sto)
    }

    pub const fn is_closing(self) -> bool {
        matches!(self, Self::Btc | Self::Stc)
    }
}

/// Lifecycle state of an order chain.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChainStatus {
    Open,
    Closed,
}

impl ChainStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => tr!("Open"),
            Self::Closed => tr!("Closed"),
        }
    }
}

/// Recognized option or underlying strategy structure of an order chain.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StrategyKind {
    Vertical,
    IronCondor,
    IronButterfly,
    Strangle,
    Straddle,
    Calendar,
    Diagonal,
    Butterfly,
    StockAndCalls,
    StockAndPuts,
    Collar,
    ShortPut,
    LongPut,
    ShortCall,
    LongCall,
    LongStock,
    ShortStock,
    LongFuture,
    ShortFuture,
    Long,
    Short,
    Custom,
}

impl StrategyKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Vertical => tr!("Vertical"),
            Self::IronCondor => tr!("Iron Condor"),
            Self::IronButterfly => tr!("Iron Butterfly"),
            Self::Strangle => tr!("Strangle"),
            Self::Straddle => tr!("Straddle"),
            Self::Calendar => tr!("Calendar"),
            Self::Diagonal => tr!("Diagonal"),
            Self::Butterfly => tr!("Butterfly"),
            Self::StockAndCalls => tr!("Stock + Calls"),
            Self::StockAndPuts => tr!("Stock + Puts"),
            Self::Collar => tr!("Collar"),
            Self::ShortPut => tr!("Short Put"),
            Self::LongPut => tr!("Long Put"),
            Self::ShortCall => tr!("Short Call"),
            Self::LongCall => tr!("Long Call"),
            Self::LongStock => tr!("Long Stock"),
            Self::ShortStock => tr!("Short Stock"),
            Self::LongFuture => tr!("Long Future"),
            Self::ShortFuture => tr!("Short Future"),
            Self::Long => tr!("Long"),
            Self::Short => tr!("Short"),
            Self::Custom => tr!("Custom"),
        }
    }
}

/// One currently open leg belonging to an [`OrderChain`].
#[derive(Clone, Debug, PartialEq)]
pub struct OpenLeg {
    pub instrument_key: String,
    pub display_symbol: String,
    pub asset: AssetType,
    pub multiplier: f64,
    pub signed_quantity: f64,
    pub avg_entry_price: f64,
    pub mark_price: f64,
    pub mark_live: bool,
    pub market_value: f64,
    pub unrealized_pnl: f64,
    /// Calendar days to expiration at `now_ms`, for option legs.
    pub dte: Option<i64>,
}

/// One leg execution inside a [`ChainOrderEvent`].
#[derive(Clone, Debug, PartialEq)]
pub struct ChainTransaction {
    pub id: String,
    pub instrument_key: String,
    pub display_symbol: String,
    pub asset: AssetType,
    pub action: ChainAction,
    pub quantity: f64,
    pub price: f64,
    pub multiplier: f64,
    pub commission: f64,
    pub net_cash_flow: f64,
    pub timestamp_ms: i64,
    /// DTE at the time of execution, if option expiry is known.
    pub dte_at_trade: Option<i64>,
}

/// A grouped order / roll event within an [`OrderChain`].
#[derive(Clone, Debug, PartialEq)]
pub struct ChainOrderEvent {
    pub timestamp_ms: i64,
    pub is_roll: bool,
    /// Positive = net credit received, negative = net debit paid (in dollars, after commissions).
    pub net_cash_flow: f64,
    /// Per-unit net credit (+) or debit (-) for display (e.g. `+$1.45 Cr` or `-$0.80 Db`).
    pub net_price: f64,
    pub total_commissions: f64,
    pub legs: Vec<ChainTransaction>,
}

/// One logical order chain on an underlying, tracking its full roll lineage and P&L.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderChain {
    /// Deterministic key stable across rebuilds so expanded/selected UI state survives live ticks.
    pub id: String,
    pub origin: ChainOrigin,
    pub account: String,
    pub underlying: String,
    pub strategy: StrategyKind,
    pub status: ChainStatus,
    pub opened_at_ms: i64,
    pub last_activity_ms: i64,
    pub closed_at_ms: Option<i64>,
    /// Cumulative realized + unrealized net P&L across the entire chain and all rolls.
    pub total_pnl: f64,
    pub realized_pnl: f64,
    pub unrealized_pnl: f64,
    /// Net cumulative credit (+) or debit (-) per primary unit across all rolls ("Trade Price").
    pub avg_trade_price: f64,
    /// Current net liquidation mark per primary unit of the open package, `None` when closed.
    pub mark_price: Option<f64>,
    /// Absolute cost / capital basis of the chain (adjusted basis for stock+options).
    pub cost_basis: f64,
    pub total_commissions: f64,
    pub roll_count: usize,
    pub open_legs: Vec<OpenLeg>,
    /// Chronological order/roll history (oldest first).
    pub events: Vec<ChainOrderEvent>,
}

impl OrderChain {
    pub fn is_gain(&self) -> bool {
        self.total_pnl >= 0.0
    }

    pub fn is_open(&self) -> bool {
        self.status == ChainStatus::Open
    }

    /// Compact roll label, e.g. `1 roll` / `3 rolls`, or `None` when unrolled.
    pub fn roll_badge(&self) -> Option<String> {
        (self.roll_count > 0).then(|| tr_n!(self.roll_count, "{count} roll", "{count} rolls"))
    }
}

/// Timeframe window for the Order Chains filter bar.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChainTimeframe {
    Days30,
    Days60,
    Days180,
    #[default]
    All,
}

impl ChainTimeframe {
    pub const ALL: [Self; 4] = [Self::Days30, Self::Days60, Self::Days180, Self::All];

    pub fn label(self) -> &'static str {
        match self {
            Self::Days30 => tr!("30d"),
            Self::Days60 => tr!("60d"),
            Self::Days180 => tr!("180d"),
            Self::All => tr!("All"),
        }
    }

    pub const fn days(self) -> Option<i64> {
        match self {
            Self::Days30 => Some(30),
            Self::Days60 => Some(60),
            Self::Days180 => Some(180),
            Self::All => None,
        }
    }
}

/// Tastytrade-style compact filter state (persisted in `Panel.settings`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct ChainFilter {
    pub gain: bool,
    pub loss: bool,
    pub open: bool,
    pub closed: bool,
    pub timeframe: ChainTimeframe,
    /// When true and linked to a chart, automatically scopes chains to the linked underlying.
    pub follow_linked: bool,
}

impl Default for ChainFilter {
    fn default() -> Self {
        Self {
            gain: true,
            loss: true,
            open: true,
            closed: true,
            timeframe: ChainTimeframe::All,
            follow_linked: false,
        }
    }
}

impl ChainFilter {
    /// Returns whether `chain` passes all active status, timeframe, and underlying filters.
    pub fn matches(
        &self,
        chain: &OrderChain,
        now_ms: i64,
        query: &str,
        linked_underlying: Option<&str>,
    ) -> bool {
        // Gain / Loss filter: if both are on or both are off, show both.
        if self.gain != self.loss {
            if self.gain && !chain.is_gain() {
                return false;
            }
            if self.loss && chain.is_gain() {
                return false;
            }
        }
        // Open / Closed filter: if both are on or both are off, show both.
        if self.open != self.closed {
            if self.open && !chain.is_open() {
                return false;
            }
            if self.closed && chain.is_open() {
                return false;
            }
        }
        if let Some(days) = self.timeframe.days() {
            let cutoff = now_ms.saturating_sub(days * DAY_MS);
            if chain.last_activity_ms < cutoff {
                return false;
            }
        }
        if self.follow_linked
            && let Some(linked) = linked_underlying
            && !linked.is_empty()
            && !chain.underlying.eq_ignore_ascii_case(linked)
        {
            return false;
        }
        let q = query.trim();
        if !q.is_empty() {
            let q_up = q.to_ascii_uppercase();
            let hit_underlying = chain.underlying.to_ascii_uppercase().contains(&q_up);
            let hit_strategy = chain
                .strategy
                .label()
                .to_ascii_uppercase()
                .contains(&q_up);
            if !hit_underlying && !hit_strategy {
                return false;
            }
        }
        true
    }
}

/// Aggregated summary of a filtered set of order chains.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChainSummary {
    pub total_chains: usize,
    pub open_chains: usize,
    pub closed_chains: usize,
    pub total_pnl: f64,
    pub realized_pnl: f64,
    pub unrealized_pnl: f64,
    pub total_rolls: usize,
}

impl ChainSummary {
    pub fn of<'a>(chains: impl IntoIterator<Item = &'a OrderChain>) -> Self {
        let mut s = Self::default();
        for chain in chains {
            s.total_chains += 1;
            if chain.is_open() {
                s.open_chains += 1;
            } else {
                s.closed_chains += 1;
            }
            s.total_pnl += chain.total_pnl;
            s.realized_pnl += chain.realized_pnl;
            s.unrealized_pnl += chain.unrealized_pnl;
            s.total_rolls += chain.roll_count;
        }
        s
    }
}

/// Complete immutable snapshot rendered by the Order Chains UI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChainSnapshot {
    pub chains: Vec<OrderChain>,
    pub has_paper_source: bool,
    pub has_ibkr_source: bool,
    pub generated_at_ms: i64,
}

impl ChainSnapshot {
    pub fn filtered<'a>(
        &'a self,
        filter: &ChainFilter,
        now_ms: i64,
        query: &str,
        linked_underlying: Option<&str>,
    ) -> Vec<&'a OrderChain> {
        self.chains
            .iter()
            .filter(|c| filter.matches(c, now_ms, query, linked_underlying))
            .collect()
    }
}

/// Formats a signed currency amount (e.g. `+$1,245.50`, `-$320.00`), or `••••` under privacy mode.
pub fn format_signed_money(value: f64, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    if !value.is_finite() {
        return "—".to_owned();
    }
    let abs = value.abs();
    let formatted = format_grouped_2dp(abs);
    if value > 0.004 {
        format!("+${formatted}")
    } else if value < -0.004 {
        format!("-${formatted}")
    } else {
        "$0.00".to_owned()
    }
}

/// Formats an unsigned currency amount (e.g. `$4,200.00`), or `••••` under privacy mode.
pub fn format_money(value: f64, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    if !value.is_finite() {
        return "—".to_owned();
    }
    format!("${}", format_grouped_2dp(value.abs()))
}

/// Formats a per-unit net trade price with Credit/Debit suffix (e.g. `$2.45 Cr` / `$1.80 Db`),
/// or `••••` under privacy mode.
pub fn format_trade_price(price: f64, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    if !price.is_finite() {
        return "—".to_owned();
    }
    let abs = price.abs();
    let formatted = format_grouped_2dp(abs);
    if price > 0.0005 {
        format!("${formatted} Cr")
    } else if price < -0.0005 {
        format!("${formatted} Db")
    } else {
        "$0.00".to_owned()
    }
}

/// Formats a mark price per unit (e.g. `$1.25 Cr` / `$1.25 Db`), or `—` when closed, or `••••`
/// under privacy mode.
pub fn format_mark_price(price: Option<f64>, privacy: bool) -> String {
    let Some(val) = price else {
        return "—".to_owned();
    };
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    format_trade_price(val, false)
}

/// Formats a quantity cleanly without trailing `.0` for whole contracts/shares.
pub fn format_qty(qty: f64) -> String {
    if !qty.is_finite() {
        return "—".to_owned();
    }
    let rounded = qty.round();
    if (qty - rounded).abs() < 1e-6 {
        format!("{}", rounded as i64)
    } else {
        let s = format!("{qty:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Formats a signed quantity (`+100`, `-2`).
pub fn format_signed_qty(qty: f64) -> String {
    if !qty.is_finite() {
        return "—".to_owned();
    }
    let abs = format_qty(qty.abs());
    if qty > 1e-6 {
        format!("+{abs}")
    } else if qty < -1e-6 {
        format!("-{abs}")
    } else {
        "0".to_owned()
    }
}

fn format_grouped_2dp(abs: f64) -> String {
    let fixed = format!("{abs:.2}");
    let Some((whole, frac)) = fixed.split_once('.') else {
        return fixed;
    };
    let mut out = String::with_capacity(fixed.len() + whole.len() / 3);
    let len = whole.len();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out.push('.');
    out.push_str(frac);
    out
}

/// Normalizes an underlying ticker from a chart symbol (handles OCC option strings, prefixes,
/// and case normalization).
pub fn normalize_underlying(symbol: &str) -> String {
    let trimmed = symbol.trim();
    if let Some(occ) = local_charts_market_core::market::option::parse(trimmed) {
        return occ.root.to_ascii_uppercase();
    }
    let bare = trimmed
        .rsplit_once(':')
        .map_or(trimmed, |(_, rest)| rest);
    bare.to_ascii_uppercase()
}
