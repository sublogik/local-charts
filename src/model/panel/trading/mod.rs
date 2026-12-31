//! Pure domain model for the four read-only Trading Desk grid panels:
//! `PanelKind::Positions`, `PanelKind::Orders`, `PanelKind::Trades`, and `PanelKind::Balances`.
//!
//! Strictly read-only: projects Paper Trading snapshots and read-only IBKR account snapshots
//! without ever issuing broker writes or mutations. Every monetary figure, balance, P&L, and
//! account identifier passes through the privacy mask gate (`PRIVACY_MASK`) and strict
//! `NaN`/`Inf` validation (`MISSING`).

pub mod balances;
pub mod orders;
pub mod paper;
pub mod positions;
pub mod protection;
pub mod trades;

#[cfg(test)]
mod tests;

use crate::format::group_thousands;
use crate::i18n::tr;
use serde::{Deserialize, Serialize};

pub use balances::AccountBalances;
pub use orders::{OrderRow, OrderSide};
pub use positions::PositionRow;
pub use protection::{ProtectionState, ProtectionSummary};
pub use trades::TradeRow;

/// Milliseconds in one UTC calendar day.
pub const DAY_MS: i64 = 86_400_000;

/// Mask rendered for every money figure, P&L, balance, currency total, and account identifier
/// when Privacy Mode is enabled.
pub const PRIVACY_MASK: &str = "••••";

/// Placeholder for missing, unset, or non-finite numeric figures (never faked as `$0`).
pub const MISSING: &str = "—";

/// Source of a trading account, position, order, trade, or balance record.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TradingOrigin {
    #[default]
    Paper,
    Ibkr,
}

impl TradingOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::Paper => tr!("Paper"),
            Self::Ibkr => "IBKR",
        }
    }
}

/// Account selector option shared across Positions, Orders, Trades, and Balances panels.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountOption {
    /// Stable key: `"paper:<id>"` or `"ibkr:<account>"`.
    pub id: String,
    pub label: String,
    pub origin: TradingOrigin,
    /// True when the user confirmed this account as a real-money live IBKR account.
    pub is_live: bool,
    pub base_currency: String,
}

impl AccountOption {
    /// Displays the account label masked when Privacy Mode is enabled.
    pub fn display_label(&self, privacy: bool) -> String {
        mask_account(&self.label, self.origin, privacy)
    }
}

/// Read-only connection / data status banner shown at the top of a trading panel when non-Ready.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum TradingStatus {
    #[default]
    Ready,
    Loading,
    ReadOnly(String),
    Lost(String),
}

/// Complete immutable read-only trading desk snapshot consumed by all 4 grid panels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TradingSnapshot {
    pub accounts: Vec<AccountOption>,
    pub positions: Vec<PositionRow>,
    pub orders: Vec<OrderRow>,
    pub trades: Vec<TradeRow>,
    pub balances: Vec<AccountBalances>,
    pub has_paper: bool,
    pub has_ibkr: bool,
    pub ibkr_read_only: bool,
    pub status: TradingStatus,
    pub generated_at_ms: i64,
    pub ibkr_confirmed_ms: Option<i64>,
}

impl TradingSnapshot {
    /// True when neither Paper Trading nor IBKR has any accounts or trading records yet.
    pub fn is_unconfigured(&self) -> bool {
        !self.has_paper && !self.has_ibkr
    }
}

/// Validates a numeric value, rejecting `NaN` and infinities.
#[inline]
pub fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

/// Validates an optional numeric value, rejecting `NaN` and infinities.
#[inline]
pub fn finite_opt(value: Option<f64>) -> Option<f64> {
    value.and_then(finite)
}

/// Masks an account identifier or account name under Privacy Mode.
pub fn mask_account(label: &str, origin: TradingOrigin, privacy: bool) -> String {
    if privacy {
        match origin {
            TradingOrigin::Paper => format!("{} {PRIVACY_MASK}", tr!("Paper")),
            TradingOrigin::Ibkr => format!("IBKR {PRIVACY_MASK}"),
        }
    } else {
        label.to_owned()
    }
}

/// Redacts any whitespace-delimited word containing digits (amounts, margins, account numbers,
/// order IDs) inside broker reason/warning text when Privacy Mode is enabled.
pub fn redact_sensitive_text(text: &str, privacy: bool) -> String {
    if !privacy {
        return text.to_owned();
    }
    text.split_whitespace()
        .map(|word| {
            if word.chars().any(char::is_numeric) {
                PRIVACY_MASK
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Currency symbol prefix for common trading currencies (`$`, `€`, `£`, `¥`).
pub fn currency_symbol(currency: &str) -> Option<&'static str> {
    match currency.trim().to_ascii_uppercase().as_str() {
        "" | "USD" | "USDT" | "USDC" => Some("$"),
        "EUR" => Some("€"),
        "GBP" => Some("£"),
        "JPY" => Some("¥"),
        _ => None,
    }
}

/// Formats an unsigned or signed currency amount with minus strictly BEFORE the currency symbol
/// (e.g. `-$12.50`, `$1,240.00`, `-142.50 CAD`), returning `—` on missing/non-finite and `••••`
/// under Privacy Mode.
pub fn format_money_ccy(value: Option<f64>, currency: &str, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    let Some(v) = finite_opt(value) else {
        return MISSING.to_owned();
    };
    let clean = if v.abs() < 0.005 { 0.0 } else { v };
    let sign = if clean < 0.0 { "-" } else { "" };
    let abs = group_thousands(&format!("{:.2}", clean.abs()));
    let ccy = currency.trim();
    if let Some(sym) = currency_symbol(ccy) {
        if ccy.is_empty() || ccy.eq_ignore_ascii_case("USD") {
            format!("{sign}{sym}{abs}")
        } else {
            format!("{sign}{sym}{abs} {}", ccy.to_ascii_uppercase())
        }
    } else {
        format!("{sign}{abs} {}", ccy.to_ascii_uppercase())
    }
}

/// Formats a signed P&L amount with explicit `+` / `-` before the currency symbol
/// (e.g. `+$1,420.50`, `-$12.50`, `$0.00`), returning `—` on missing/non-finite and `••••` under
/// Privacy Mode.
pub fn format_signed_money_ccy(value: Option<f64>, currency: &str, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    let Some(v) = finite_opt(value) else {
        return MISSING.to_owned();
    };
    let clean = if v.abs() < 0.005 { 0.0 } else { v };
    let sign = if clean > 0.0 {
        "+"
    } else if clean < 0.0 {
        "-"
    } else {
        ""
    };
    let abs = group_thousands(&format!("{:.2}", clean.abs()));
    let ccy = currency.trim();
    if let Some(sym) = currency_symbol(ccy) {
        if ccy.is_empty() || ccy.eq_ignore_ascii_case("USD") {
            format!("{sign}{sym}{abs}")
        } else {
            format!("{sign}{sym}{abs} {}", ccy.to_ascii_uppercase())
        }
    } else {
        format!("{sign}{abs} {}", ccy.to_ascii_uppercase())
    }
}

/// Formats a numeric amount without a currency prefix/suffix (used in per-currency ledger tables
/// where column 1 already identifies the currency). Enforces minus-before-digits, `—` on
/// missing/non-finite, and `••••` under Privacy Mode.
pub fn format_ledger_amount(value: Option<f64>, signed: bool, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    let Some(v) = finite_opt(value) else {
        return MISSING.to_owned();
    };
    let clean = if v.abs() < 0.005 { 0.0 } else { v };
    let sign = if clean < 0.0 {
        "-"
    } else if signed && clean > 0.0 {
        "+"
    } else {
        ""
    };
    let abs = group_thousands(&format!("{:.2}", clean.abs()));
    format!("{sign}{abs}")
}

/// Convenience USD/default-currency money formatter.
#[cfg(test)]
pub fn format_money(value: Option<f64>, privacy: bool) -> String {
    format_money_ccy(value, "USD", privacy)
}

/// Convenience USD/default-currency signed P&L formatter.
#[cfg(test)]
pub fn format_signed_money(value: Option<f64>, privacy: bool) -> String {
    format_signed_money_ccy(value, "USD", privacy)
}

/// Formats a market price (not masked by Privacy Mode: market prices are public), returning `—`
/// for missing, non-finite, or negative prices unless `allow_negative` (for combo net debit/credit).
pub fn format_price(value: Option<f64>, allow_negative: bool) -> String {
    let Some(v) = finite_opt(value) else {
        return MISSING.to_owned();
    };
    if !allow_negative && v < 0.0 {
        return MISSING.to_owned();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    let abs = v.abs();
    let text = format!("{abs:.6}");
    let trimmed = text.trim_end_matches('0');
    let decimals = trimmed.len() - trimmed.find('.').map_or(trimmed.len(), |dot| dot + 1);
    let formatted = if decimals < 2 {
        group_thousands(&format!("{abs:.2}"))
    } else {
        group_thousands(trimmed)
    };
    format!("{sign}{formatted}")
}

/// Formats a price with optional foreign currency suffix (omits `USD` for compact tables when
/// `always_show_ccy` is false).
pub fn format_price_ccy(
    value: Option<f64>,
    currency: &str,
    always_show_ccy: bool,
    allow_negative: bool,
) -> String {
    let base = format_price(value, allow_negative);
    if base == MISSING {
        return base;
    }
    let ccy = currency.trim();
    if ccy.is_empty() || (!always_show_ccy && ccy.eq_ignore_ascii_case("USD")) {
        base
    } else {
        format!("{base} {}", ccy.to_ascii_uppercase())
    }
}

/// Formats a percentage with 1 decimal place (`+1.8%`, `-2.4%`, `0.0%` for `|v| < 0.05`),
/// returning `—` on missing/non-finite. Never prints `-0.0%`.
pub fn format_percent(value: Option<f64>) -> String {
    let Some(v) = finite_opt(value) else {
        return MISSING.to_owned();
    };
    if v.abs() < 0.05 {
        return "0.0%".to_owned();
    }
    if v > 0.0 {
        format!("+{v:.1}%")
    } else {
        format!("{v:.1}%")
    }
}

/// Formats a non-negative percentage such as Margin Cushion (`85.2%`, `0.0%` for `|v| < 0.05`),
/// returning `—` on missing/non-finite.
pub fn format_unsigned_percent(value: Option<f64>) -> String {
    let Some(v) = finite_opt(value) else {
        return MISSING.to_owned();
    };
    if v.abs() < 0.05 {
        "0.0%".to_owned()
    } else {
        format!("{v:.1}%")
    }
}

/// Formats an unsigned quantity preserving fractional shares (`100.3`, `1,250`), returning `—` on
/// non-finite values.
pub fn format_qty(value: f64) -> String {
    let Some(v) = finite(value) else {
        return MISSING.to_owned();
    };
    let abs = v.abs();
    if (abs - abs.round()).abs() < 1e-6 {
        group_thousands(&format!("{}", abs.round() as i64))
    } else {
        let text = format!("{abs:.6}");
        let trimmed = text.trim_end_matches('0').trim_end_matches('.');
        group_thousands(trimmed)
    }
}

/// Formats a signed position quantity (`+100.3`, `-50`, `0`), masked under Privacy Mode.
pub fn format_signed_qty(value: f64, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    let Some(v) = finite(value) else {
        return MISSING.to_owned();
    };
    if v.abs() < 1e-9 {
        return "0".to_owned();
    }
    let abs = format_qty(v);
    if v > 0.0 {
        format!("+{abs}")
    } else {
        format!("-{abs}")
    }
}

/// Formats an FX rate with 4 decimal places (`1.3842`), returning `—` on non-finite or `<= 0`.
pub fn format_fx_rate(value: Option<f64>) -> String {
    let Some(v) = finite_opt(value).filter(|v| *v > 0.0) else {
        return MISSING.to_owned();
    };
    format!("{v:.4}")
}

/// Formats a timestamp as `HH:MM:SS` UTC/local clock string, or `—` when missing.
pub fn format_clock_hms(ms: Option<i64>) -> String {
    let Some(ms) = ms.filter(|&t| t > 0) else {
        return MISSING.to_owned();
    };
    let secs = ms.div_euclid(1_000).rem_euclid(86_400);
    let h = secs / 3_600;
    let m = (secs % 3_600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Normalizes an underlying ticker from an OCC option symbol, exchange prefix, or raw ticker.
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
