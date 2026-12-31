//! Protection Keeper: pure stop-coverage and over-allocation analysis for open positions.
//!
//! For every open position, inspects working closing-side exit orders on the same account and
//! instrument to determine:
//! - `covered / held`: how much of the held position has a working protective stop
//! - `OverAllocated`: when working exits exceed held shares (risk of flipping short/long!)
//! - `Partial`: when `0 < covered < held`
//! - `NoStop`: when `covered == 0`
//! - `RthOnly`: when `covered >= held`, but every protective stop is restricted to regular hours

use super::{MISSING, OrderSide, TradingOrigin, finite, format_qty};
use crate::i18n::tr;
use std::collections::BTreeMap;

/// Classification of a position's stop protection.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ProtectionState {
    /// Fully covered (`covered >= held`) with extended-hours-capable stop or 24h market.
    Protected,
    /// Partially covered (`0 < covered < held`).
    Partial,
    /// No working protective stop covers this position.
    #[default]
    NoStop,
    /// Working closing exits exceed held position quantity (short/reversal risk).
    OverAllocated,
    /// Fully covered (`covered >= held`), but protective stop(s) only trigger during RTH.
    RthOnly,
}

impl ProtectionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Protected => tr!("Protected"),
            Self::Partial => tr!("Partial"),
            Self::NoStop => tr!("No stop"),
            Self::OverAllocated => tr!("Over-allocated"),
            Self::RthOnly => tr!("RTH only"),
        }
    }
}

/// Minimal order input required by the Protection Keeper calculator.
#[derive(Clone, Debug, PartialEq)]
pub struct ProtectionOrderInput {
    pub origin: TradingOrigin,
    pub account_id: String,
    pub instrument_key: String,
    pub side: OrderSide,
    /// Remaining working quantity (`total - filled`, clamped >= 0).
    pub remaining_qty: f64,
    /// True if this order acts as a protective stop (`Stop`, `StopLimit`, `Trail`, `TrailLimit`,
    /// or Paper `StopLoss`).
    pub is_protective_stop: bool,
    /// True if this order is a closing exit (stop or take-profit/closing limit).
    pub is_closing_exit: bool,
    /// True if this order is active outside Regular Trading Hours.
    pub outside_rth: bool,
    /// True if this order is currently `PendingCancel` / `Cancelling`.
    pub pending_cancel: bool,
    /// Optional OCA / OCO group id. Orders sharing a group cancel one another, so their paired
    /// quantities do not double-count against `held_qty`.
    pub oca_group: Option<String>,
}

/// Protection Keeper summary for one open position.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProtectionSummary {
    /// Absolute held position quantity (0 when invalid/flat).
    pub held_qty: f64,
    /// Working protective stop quantity covering this position (excluding `PendingCancel`).
    pub covered_qty: f64,
    /// Effective total working exit quantity (accounting for OCA/OCO pairs).
    pub effective_exit_qty: f64,
    /// True when all active protective stops are restricted to RTH (`!outside_rth`).
    pub rth_only: bool,
    /// True when at least one protective stop is `PendingCancel`.
    pub pending_cancel: bool,
    pub state: ProtectionState,
}

impl ProtectionSummary {
    /// Compact ratio string for the `Stop` column (e.g. `80/100`, `100/100`, `0/100`, `120/100!`),
    /// or `—` when `held_qty` is invalid or zero.
    pub fn ratio_text(&self) -> String {
        if !self.held_qty.is_finite() || self.held_qty <= 1e-9 {
            return MISSING.to_owned();
        }
        let held = format_qty(self.held_qty);
        match self.state {
            ProtectionState::OverAllocated => {
                let over = self.effective_exit_qty.max(self.covered_qty);
                format!("{}/{held}!", format_qty(over))
            }
            _ => format!("{}/{held}", format_qty(self.covered_qty)),
        }
    }

    /// Plain-English tooltip describing exact coverage and warnings.
    pub fn detail_text(&self) -> String {
        if !self.held_qty.is_finite() || self.held_qty <= 1e-9 {
            return MISSING.to_owned();
        }
        let covered = format_qty(self.covered_qty);
        let held = format_qty(self.held_qty);
        match self.state {
            ProtectionState::OverAllocated => {
                let exits = format_qty(self.effective_exit_qty.max(self.covered_qty));
                tr!(
                    "Exits ({exits}) exceed position ({held}) — risk of reversing position.",
                    exits = exits,
                    held = held
                )
            }
            ProtectionState::NoStop if self.pending_cancel => {
                tr!("Stop pending cancel — position currently unprotected.").to_owned()
            }
            ProtectionState::NoStop => {
                tr!("No working stop order protects this position.").to_owned()
            }
            ProtectionState::Partial => tr!(
                "Protected {covered} of {held} — remaining position has no stop.",
                covered = covered,
                held = held
            ),
            ProtectionState::RthOnly => tr!(
                "Protected {covered} of {held} (regular trading hours only).",
                covered = covered,
                held = held
            ),
            ProtectionState::Protected => tr!(
                "Protected {covered} of {held}.",
                covered = covered,
                held = held
            ),
        }
    }
}

/// Computes the [`ProtectionSummary`] for a single open position against all working orders.
pub fn evaluate_protection(
    origin: TradingOrigin,
    account_id: &str,
    instrument_key: &str,
    signed_position_qty: f64,
    working_orders: &[ProtectionOrderInput],
) -> ProtectionSummary {
    let Some(signed) = finite(signed_position_qty) else {
        return ProtectionSummary::default();
    };
    let held_qty = signed.abs();
    if held_qty <= 1e-9 {
        return ProtectionSummary::default();
    }

    // Closing side is opposite the open position direction.
    let closing_side = if signed > 0.0 {
        OrderSide::Sell
    } else {
        OrderSide::Buy
    };

    let mut covered_qty = 0.0_f64;
    let mut stop_total_including_cancelling = 0.0_f64;
    let mut standalone_exit_qty = 0.0_f64;
    let mut any_active_stop = false;
    let mut any_outside_rth_stop = false;
    let mut pending_cancel = false;

    // Track OCA/OCO groups so paired TP + SL on the same shares count once, not twice.
    // Tuple is `(stop_sum_in_group, non_stop_sum_in_group)`.
    let mut oca_groups: BTreeMap<&str, (f64, f64)> = BTreeMap::new();

    for order in working_orders {
        if order.origin != origin
            || order.account_id != account_id
            || order.instrument_key != instrument_key
            || order.side != closing_side
        {
            continue;
        }
        let Some(rem) = finite(order.remaining_qty).filter(|&q| q > 1e-9) else {
            continue;
        };

        if order.is_protective_stop {
            stop_total_including_cancelling += rem;
            if order.pending_cancel {
                pending_cancel = true;
            } else {
                covered_qty += rem;
                any_active_stop = true;
                if order.outside_rth {
                    any_outside_rth_stop = true;
                }
            }
        }

        if order.is_closing_exit || order.is_protective_stop {
            if let Some(group) = order.oca_group.as_deref().filter(|g| !g.trim().is_empty()) {
                let entry = oca_groups.entry(group).or_insert((0.0, 0.0));
                if order.is_protective_stop {
                    entry.0 += rem;
                } else {
                    entry.1 += rem;
                }
            } else {
                standalone_exit_qty += rem;
            }
        }
    }

    let oca_exit_qty: f64 = oca_groups
        .values()
        .map(|(stops, targets)| stops.max(*targets))
        .sum();
    let effective_exit_qty = (standalone_exit_qty + oca_exit_qty).max(stop_total_including_cancelling);

    let rth_only = any_active_stop && !any_outside_rth_stop;

    let eps = 1e-6;
    let state = if effective_exit_qty > held_qty + eps || covered_qty > held_qty + eps {
        ProtectionState::OverAllocated
    } else if covered_qty <= eps {
        ProtectionState::NoStop
    } else if covered_qty + eps < held_qty {
        ProtectionState::Partial
    } else if rth_only {
        ProtectionState::RthOnly
    } else {
        ProtectionState::Protected
    };

    ProtectionSummary {
        held_qty,
        covered_qty,
        effective_exit_qty,
        rth_only,
        pending_cancel,
        state,
    }
}
