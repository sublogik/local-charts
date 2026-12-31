//! Pure domain types and Margin Cushion health calculation for `PanelKind::Balances`.

use super::{TradingOrigin, finite_opt};
use serde::{Deserialize, Serialize};

/// One monetary figure with its currency code.
#[derive(Clone, Debug, PartialEq)]
pub struct BalanceMoney {
    pub amount: f64,
    pub currency: String,
}

impl BalanceMoney {
    pub fn new(amount: f64, currency: impl Into<String>) -> Option<Self> {
        amount.is_finite().then(|| Self {
            amount,
            currency: currency.into(),
        })
    }
}

/// Four-column margin / liquidity matrix:
/// `Current | Look-ahead | No Discounts | Post-Expiry`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MarginOutlook {
    pub current: Option<BalanceMoney>,
    pub look_ahead: Option<BalanceMoney>,
    pub no_discounts: Option<BalanceMoney>,
    pub post_expiry: Option<BalanceMoney>,
}

/// One currency row inside the `Balances by Currency` table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CurrencyBalanceRow {
    pub currency: String,
    pub total_cash: Option<f64>,
    pub settled_cash: Option<f64>,
    pub fx_cash: Option<f64>,
    pub interest: Option<f64>,
    pub stock: Option<f64>,
    pub options: Option<f64>,
    pub futures: Option<f64>,
    pub future_options: Option<f64>,
    pub net_liquidation: Option<f64>,
    pub unrealized_pnl: Option<f64>,
    pub realized_pnl: Option<f64>,
    pub fx_rate: Option<f64>,
}

/// Color-coded health tier for `Margin Cushion %`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CushionHealth {
    /// `> 20%` — healthy green.
    Healthy,
    /// `10%..=20%` — caution orange.
    Caution,
    /// `< 10%` — critical red (margin call risk).
    Critical,
}

/// Persisted selection for `PanelKind::Balances`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct BalancesFilter {
    /// Selected account id (`None` picks the first available account).
    pub account: Option<String>,
}

/// Complete balances, margins, liquidity, and per-currency ledger for one account.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountBalances {
    pub account_id: String,
    pub account_label: String,
    pub origin: TradingOrigin,
    pub is_live: bool,
    pub base_currency: String,
    /// Timestamp when account balance values were last updated (IBKR ~3m cadence).
    pub updated_ms: Option<i64>,
    /// Timestamp when live P&L stream last updated.
    pub pnl_updated_ms: Option<i64>,
    /// True when IBKR reports `AccountReady = false`.
    pub resetting: bool,

    // Card 1 — Equity & Cash
    pub net_liquidation: Option<BalanceMoney>,
    pub net_liq_uncertainty: Option<BalanceMoney>,
    pub equity_with_loan: Option<BalanceMoney>,
    pub gross_position_value: Option<BalanceMoney>,
    pub total_cash: Option<BalanceMoney>,
    pub settled_cash: Option<BalanceMoney>,
    pub unsettled_cash: Option<BalanceMoney>,
    pub month_interest: Option<BalanceMoney>,
    pub accrued_dividends: Option<BalanceMoney>,
    pub pending_card_charges: Option<BalanceMoney>,

    // Card 2 — Margin Requirements
    pub initial_margin: MarginOutlook,
    pub maintenance_margin: MarginOutlook,
    pub look_ahead_next_change_ms: Option<i64>,

    // Card 3 — Liquidity & Buying Power
    pub available_funds: MarginOutlook,
    pub excess_liquidity: MarginOutlook,
    pub buying_power: Option<BalanceMoney>,
    /// Margin cushion as a percentage (`0.0..=100.0`).
    pub margin_cushion_pct: Option<f64>,

    // Card 4 — Balances by Currency
    pub currencies: Vec<CurrencyBalanceRow>,
}

impl AccountBalances {
    /// Evaluates the health tier of `margin_cushion_pct` (green >20%, orange 10–20%, red <10%).
    pub fn cushion_health(&self) -> Option<CushionHealth> {
        cushion_health(self.margin_cushion_pct)
    }

    /// True when excess liquidity is negative or margin cushion is below 10%.
    pub fn is_margin_at_risk(&self) -> bool {
        let neg_excess = self
            .excess_liquidity
            .current
            .as_ref()
            .is_some_and(|m| m.amount.is_finite() && m.amount < 0.0);
        neg_excess || self.cushion_health() == Some(CushionHealth::Critical)
    }
}

/// Maps a margin cushion percentage (`0..100`) to its color-coded health tier.
pub fn cushion_health(cushion_pct: Option<f64>) -> Option<CushionHealth> {
    let pct = finite_opt(cushion_pct)?;
    if pct < 10.0 {
        Some(CushionHealth::Critical)
    } else if pct <= 20.0 {
        Some(CushionHealth::Caution)
    } else {
        Some(CushionHealth::Healthy)
    }
}

/// Computes `Margin Cushion %` from a raw IBKR cushion fraction (`0.0..=1.0`, or already in
/// `0..100` if > 1.5), returning `None` on non-finite values.
pub fn normalize_cushion_pct(raw_fraction: Option<f64>) -> Option<f64> {
    let v = finite_opt(raw_fraction)?;
    if v.abs() <= 1.5 {
        Some(v * 100.0)
    } else {
        Some(v)
    }
}

/// Computes `Margin Cushion %` from `excess_liquidity / net_liquidation * 100`, clamped to
/// finite values (returns `None` if `net_liquidation <= 0` or non-finite).
pub fn compute_cushion_pct(excess_liquidity: Option<f64>, net_liquidation: Option<f64>) -> Option<f64> {
    let excess = finite_opt(excess_liquidity)?;
    let net_liq = finite_opt(net_liquidation).filter(|&nl| nl > 1e-9)?;
    let pct = (excess / net_liq) * 100.0;
    pct.is_finite().then_some(pct)
}
