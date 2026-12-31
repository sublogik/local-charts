//! Pure futures term-structure mathematics: Contango / Backwardation / Flat classification,
//! calendar spreads (`M1 -> M2`), annualized roll yield %, and edge-case safety.

use crate::i18n::tr;
use serde::{Deserialize, Serialize};

/// Threshold below which annualized roll slope is treated as Flat (`0.25%` annualized) AND
/// relative M1->M2 price spread is below `0.03%`.
const FLAT_SPREAD_PCT: f64 = 0.03;
const FLAT_ANNUALIZED_PCT: f64 = 0.25;

/// Shape of the futures forward curve between the front and deferred expiries.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermStructureState {
    /// Far contract trades above near contract (upward-sloping curve; negative long roll yield).
    Contango,
    /// Far contract trades below near contract (downward-sloping curve; positive long roll yield).
    Backwardation,
    /// Near and far prices are effectively equal, or fewer than 2 contracts have valid prices.
    #[default]
    Flat,
}

impl TermStructureState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Contango => tr!("Contango"),
            Self::Backwardation => tr!("Backwardation"),
            Self::Flat => tr!("Flat"),
        }
    }
}

/// Front-to-second-month (`M1 -> M2`) calendar spread and annualized roll yield.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarSpread {
    pub near_symbol: String,
    pub far_symbol: String,
    /// `far_price - near_price` (positive in Contango, negative in Backwardation).
    pub spread_abs: f64,
    /// `(far - near) / near * 100.0`, `None` when `near <= 0.0` or non-finite.
    pub spread_pct: Option<f64>,
    /// Calendar days between `M1` and `M2` expiries.
    pub day_gap: i32,
    /// Annualized roll yield for a long roller: `((near - far) / near) * (365 / day_gap) * 100`.
    /// Positive in Backwardation (roll gain), negative in Contango (carry cost).
    /// `None` when `near <= 0.0`, `day_gap <= 0`, or non-finite.
    pub annualized_roll_yield_pct: Option<f64>,
}

/// Computes annualized roll yield `%` between `near_price` (`M1`) and `far_price` (`M2`) separated
/// by `day_gap` calendar days:
/// `((near - far) / near) * (365.0 / day_gap) * 100.0`.
///
/// Returns `None` on zero/negative `near_price`, non-positive `day_gap`, or any NaN/Inf input.
pub fn annualized_roll_yield(near_price: f64, far_price: f64, day_gap: i32) -> Option<f64> {
    if !near_price.is_finite()
        || !far_price.is_finite()
        || near_price <= 0.0
        || day_gap <= 0
    {
        return None;
    }
    let yield_pct = ((near_price - far_price) / near_price) * (365.0 / f64::from(day_gap)) * 100.0;
    yield_pct.is_finite().then_some(yield_pct)
}

/// Computes `(spread_abs, spread_pct, annualized_roll_yield_pct)` between two dated contracts.
pub fn compute_calendar_spread(
    near_symbol: impl Into<String>,
    far_symbol: impl Into<String>,
    near_price: f64,
    far_price: f64,
    day_gap: i32,
) -> Option<CalendarSpread> {
    if !near_price.is_finite() || !far_price.is_finite() {
        return None;
    }
    let spread_abs = far_price - near_price;
    if !spread_abs.is_finite() {
        return None;
    }
    let spread_pct = if near_price > 0.0 {
        let pct = (spread_abs / near_price) * 100.0;
        pct.is_finite().then_some(pct)
    } else {
        None
    };
    let annualized_roll_yield_pct = annualized_roll_yield(near_price, far_price, day_gap);

    Some(CalendarSpread {
        near_symbol: near_symbol.into(),
        far_symbol: far_symbol.into(),
        spread_abs,
        spread_pct,
        day_gap,
        annualized_roll_yield_pct,
    })
}

/// Classifies the forward curve from the front and far contract prices (and optional annualized
/// roll yield).
pub fn classify_term_structure(
    near_price: Option<f64>,
    far_price: Option<f64>,
    annualized_roll_pct: Option<f64>,
) -> TermStructureState {
    let (Some(near), Some(far)) = (near_price, far_price) else {
        return TermStructureState::Flat;
    };
    if !near.is_finite() || !far.is_finite() {
        return TermStructureState::Flat;
    }
    let diff = far - near;
    if !diff.is_finite() || diff == 0.0 {
        return TermStructureState::Flat;
    }
    if near > 0.0 {
        let rel_pct = (diff.abs() / near) * 100.0;
        let ann_small = annualized_roll_pct.is_some_and(|a| a.abs() < FLAT_ANNUALIZED_PCT);
        if rel_pct < FLAT_SPREAD_PCT && (annualized_roll_pct.is_none() || ann_small) {
            return TermStructureState::Flat;
        }
    }
    if diff > 0.0 {
        TermStructureState::Contango
    } else {
        TermStructureState::Backwardation
    }
}

/// Formats a signed price spread (e.g. `+$46.25` or `-$0.85`).
pub fn format_signed_spread(value: f64, decimals: u8) -> String {
    if !value.is_finite() {
        return "—".to_owned();
    }
    let sign = if value > 0.0 {
        "+"
    } else if value < 0.0 {
        "-"
    } else {
        ""
    };
    format!("{sign}{:.*}", usize::from(decimals), value.abs())
}

/// Formats a signed percentage (e.g. `+4.28%` or `-2.15%`).
pub fn format_signed_pct(value: Option<f64>) -> String {
    let Some(v) = value.filter(|v| v.is_finite()) else {
        return "—".to_owned();
    };
    let sign = if v > 0.0 {
        "+"
    } else if v < 0.0 {
        "-"
    } else {
        ""
    };
    format!("{sign}{:.2}%", v.abs())
}
