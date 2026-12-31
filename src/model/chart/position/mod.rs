//! Real open positions and their confirmed protective exits as shown on a chart.
//!
//! Strictly separate from hypothetical chart drawings (`model::drawings`): viewing, hovering,
//! or hiding a position marker never places, modifies, or cancels any order, and Interactive
//! Brokers positions remain read-only (`PositionOrigin::allows_editing` is always `false`).
//!
//! Pure domain logic: no egui types, no I/O, no side effects.

use crate::format::group_thousands;
use crate::i18n::{tr, tr_c, tr_n};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

/// Unicode minus sign (`−`), used consistently for signed quantities, losses and negative distances.
pub const MINUS: char = '\u{2212}';

/// Masked placeholder used in Privacy mode, matching `ui::account::text::COVER`.
pub const PRIVACY_MASK: &str = "••••";

/// Placeholder when a numeric figure is unavailable.
pub const UNAVAILABLE: &str = "—";

/// How open positions are displayed on one chart.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionDisplayMode {
    /// Single short label anchored at the average entry price, with confirmed stop and target
    /// labels aligned in one narrow column.
    #[default]
    Compact,
    /// Small alert-style marker beside the entry price on the price scale; details appear on
    /// hover, focus, or tap.
    MarkerOnly,
    /// No position markers or labels drawn on this chart.
    Hidden,
}

impl PositionDisplayMode {
    pub const ALL: [Self; 3] = [Self::Compact, Self::MarkerOnly, Self::Hidden];

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => tr_c!("position display", "Compact"),
            Self::MarkerOnly => tr!("Marker only"),
            Self::Hidden => tr!("Hidden"),
        }
    }
}

/// Resolves the effective display mode for a chart in a layout:
///
/// - An explicit per-chart choice (`Some(mode)`) is always respected, including when focus changes
///   in a linked grid.
/// - When unset (`None`), a linked multi-chart grid defaults to [`PositionDisplayMode::Compact`] on
///   the active (focused) chart and [`PositionDisplayMode::MarkerOnly`] on the other charts.
/// - On a single chart or an unlinked grid, unset defaults to [`PositionDisplayMode::Compact`].
pub const fn resolve_display_mode(
    explicit: Option<PositionDisplayMode>,
    linked_grid: bool,
    is_focused: bool,
) -> PositionDisplayMode {
    match explicit {
        Some(mode) => mode,
        None if linked_grid && !is_focused => PositionDisplayMode::MarkerOnly,
        None => PositionDisplayMode::Compact,
    }
}

/// Where a real position on the chart originates.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PositionOrigin {
    /// Local simulated paper trading account (supports on-chart edits and close/cancel actions).
    Paper,
    /// Interactive Brokers account read from TWS / IB Gateway (strictly read-only).
    Ibkr { paper: bool },
}

impl PositionOrigin {
    /// Only simulated Paper trading supports on-chart handles and order actions.
    /// Interactive Brokers is strictly read-only.
    pub const fn allows_editing(self) -> bool {
        matches!(self, Self::Paper)
    }
}

/// Direction of an open position, independent of whether it is currently in profit or loss.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PositionSide {
    Long,
    Short,
}

impl PositionSide {
    pub fn from_signed(signed_quantity: f64) -> Self {
        if signed_quantity < 0.0 {
            Self::Short
        } else {
            Self::Long
        }
    }
}

/// Visual tone for a P&L figure, independent of position direction.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PnlSign {
    Profit,
    Loss,
    Flat,
    Stale,
    Unavailable,
    Masked,
}

/// Live or stale status of a position's unrealized P&L.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PnlState {
    /// Fresh mark-to-market unrealized P&L.
    Live(f64),
    /// Quote or valuation stream is stale; never present as live profit or loss.
    Stale(Option<f64>),
    /// No valid valuation is available.
    Unavailable,
}

impl PnlState {
    pub fn sign(self, currency: &str, privacy: bool) -> PnlSign {
        if privacy {
            return PnlSign::Masked;
        }
        match self {
            Self::Live(amount) if amount.is_finite() => rounded_pnl_sign(amount, currency),
            Self::Live(_) | Self::Unavailable => PnlSign::Unavailable,
            Self::Stale(_) => PnlSign::Stale,
        }
    }

    pub const fn is_stale(self) -> bool {
        matches!(self, Self::Stale(_))
    }
}

/// Confirmed protective exit role.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ExitRole {
    Stop,
    Target,
}

impl ExitRole {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Stop => tr_c!("badge", "SL"),
            Self::Target => tr_c!("badge", "TP"),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Stop => tr!("Stop"),
            Self::Target => tr!("Target"),
        }
    }
}

/// One confirmed stop or target level attached to an open position.
#[derive(Clone, Debug, PartialEq)]
pub struct PositionExit {
    /// Stable identifier within the chart (used for hover/focus tracking).
    pub id: String,
    /// Paper order id when originating from Paper trading; always `None` for read-only IBKR.
    pub paper_order_id: Option<u64>,
    pub role: ExitRole,
    /// Confirmed trigger or limit price on the chart's price scale.
    pub price: f64,
    /// Remaining quantity covered by this exit (supports partial closes and partial exits).
    pub quantity: f64,
    /// Projected P&L if filled at `price`, distinct from live unrealized P&L.
    pub projected_pnl: Option<f64>,
    /// True only where dragging/cancelling is supported (Paper only; always `false` for IBKR).
    pub editable: bool,
    /// Whether Shift+drag moves linked bracket exits together.
    pub linked: bool,
}

/// One actual open position and its confirmed protective exits on a chart.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartPosition {
    /// Stable identity across frames (for hover, focus, and pin state).
    pub id: String,
    pub origin: PositionOrigin,
    /// Paper account id when `origin == PositionOrigin::Paper`.
    pub paper_account_id: Option<u64>,
    /// Instrument key for paper close/shift actions and context menus.
    pub instrument_key: String,
    /// Signed remaining open quantity: positive for long, negative for short.
    pub signed_quantity: f64,
    /// Average entry price per unit.
    pub average_entry_price: f64,
    /// Contract multiplier / point value for projected P&L calculations.
    pub multiplier: f64,
    /// Market tick size for distance-in-ticks calculations.
    pub tick_size: f64,
    /// Quantity formatting step (e.g. `1.0` for shares/contracts, `0.001` for crypto).
    pub quantity_increment: f64,
    /// Display currency code, e.g. `"USD"`, `"EUR"`, `"CAD"`.
    pub currency: String,
    /// Unrealized P&L state (fresh live, stale, or unavailable).
    pub unrealized_pnl: PnlState,
    /// Current fresh mark/last price, used for entry inspection distance when available.
    pub mark_price: Option<f64>,
    /// Realized P&L already booked on partial closes of this position, if any.
    pub realized_pnl: Option<f64>,
    /// Confirmed working stop and target orders protecting this position.
    pub exits: Vec<PositionExit>,
}

impl ChartPosition {
    pub fn side(&self) -> PositionSide {
        PositionSide::from_signed(self.signed_quantity)
    }

    /// Whether on-chart editing (handles, close/cancel actions) is permitted for this position.
    pub const fn allows_editing(&self) -> bool {
        self.origin.allows_editing()
    }

    /// Whether any confirmed exit on this position can be shifted together with Shift+drag.
    pub fn has_editable_exits(&self) -> bool {
        self.allows_editing() && self.exits.iter().any(|exit| exit.editable)
    }
}

/// Signed distance from average entry price to an inspected price level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelDistance {
    /// Percent move from entry in the position's favor (`+` favorable, `−` adverse).
    pub favorable_percent: f64,
    /// Tick distance from entry in the position's favor (`+` favorable, `−` adverse).
    pub favorable_ticks: Option<f64>,
}

/// Computes projected P&L for an exit level at `exit_price` covering `exit_quantity` units.
pub fn projected_pnl(
    side: PositionSide,
    entry_price: f64,
    exit_price: f64,
    exit_quantity: f64,
    multiplier: f64,
) -> Option<f64> {
    if !entry_price.is_finite()
        || !exit_price.is_finite()
        || !exit_quantity.is_finite()
        || !multiplier.is_finite()
        || exit_quantity <= 0.0
        || multiplier <= 0.0
    {
        return None;
    }
    let delta = match side {
        PositionSide::Long => exit_price - entry_price,
        PositionSide::Short => entry_price - exit_price,
    };
    let pnl = delta * exit_quantity * multiplier;
    pnl.is_finite().then_some(pnl)
}

/// Computes distance from `entry_price` to `level_price` in percent and ticks, signed in the
/// position's favorable direction so a profitable short target reads `+X.XX%` and `+N ticks`.
pub fn level_distance(
    side: PositionSide,
    entry_price: f64,
    level_price: f64,
    tick_size: f64,
) -> Option<LevelDistance> {
    if !entry_price.is_finite() || !level_price.is_finite() || entry_price.abs() <= f64::EPSILON {
        return None;
    }
    let delta = match side {
        PositionSide::Long => level_price - entry_price,
        PositionSide::Short => entry_price - level_price,
    };
    let favorable_percent = delta / entry_price.abs() * 100.0;
    if !favorable_percent.is_finite() {
        return None;
    }
    let favorable_ticks = (tick_size.is_finite() && tick_size > 0.0)
        .then(|| delta / tick_size)
        .filter(|ticks| ticks.is_finite());
    Some(LevelDistance {
        favorable_percent,
        favorable_ticks,
    })
}

// MARK: Formatting

fn currency_decimals(currency: &str) -> usize {
    if currency.eq_ignore_ascii_case("JPY") || currency.eq_ignore_ascii_case("VND") {
        0
    } else {
        2
    }
}

fn decimal_places(increment: f64) -> usize {
    if !increment.is_finite() || increment <= 0.0 {
        return 0;
    }
    for digits in 0..=8 {
        let scale = 10_f64.powi(digits);
        let scaled = increment * scale;
        if (scaled - scaled.round()).abs() < 1e-9 * scaled.abs().max(1.0) {
            return digits as usize;
        }
    }
    8
}

fn round_half_even(value: f64, digits: usize) -> f64 {
    let scale = 10_f64.powi(digits as i32);
    let scaled = value * scale;
    let floor = scaled.floor();
    let diff = scaled - floor;
    let rounded = if (diff - 0.5).abs() < 1e-9 {
        if floor % 2.0 == 0.0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        scaled.round()
    };
    rounded / scale
}

fn format_quantity_magnitude(magnitude: f64, increment: f64) -> String {
    let places = decimal_places(increment).min(8);
    let rounded = round_half_even(magnitude.abs(), places);
    let mut text = format!("{rounded:.places$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    group_thousands(&text)
}

/// Signed size for the entry label: `+2`, `−2`, `+12.5`, or `••••` in privacy mode.
pub fn format_signed_size(signed_quantity: f64, increment: f64, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    if !signed_quantity.is_finite() {
        return UNAVAILABLE.to_owned();
    }
    let mag = format_quantity_magnitude(signed_quantity, increment);
    if signed_quantity < 0.0 {
        format!("{MINUS}{mag}")
    } else if signed_quantity > 0.0 {
        format!("+{mag}")
    } else {
        "0".to_owned()
    }
}

/// Unsigned size for a stop or target exit label, or `••••` in privacy mode.
pub fn format_exit_size(quantity: f64, increment: f64, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    if !quantity.is_finite() {
        return UNAVAILABLE.to_owned();
    }
    format_quantity_magnitude(quantity, increment)
}

/// Determines the P&L sign after rounding to the currency's display decimals so `-0.00` is `Flat`.
pub fn rounded_pnl_sign(amount: f64, currency: &str) -> PnlSign {
    if !amount.is_finite() {
        return PnlSign::Unavailable;
    }
    let digits = currency_decimals(currency);
    let rounded = round_half_even(amount, digits);
    let threshold = 0.5 / 10_f64.powi(digits as i32);
    if rounded > threshold * 0.5 {
        PnlSign::Profit
    } else if rounded < -threshold * 0.5 {
        PnlSign::Loss
    } else {
        PnlSign::Flat
    }
}

/// Formats a signed money figure with its currency: `+25.00 USD`, `−12.50 USD`, `0.00 USD`.
pub fn format_money_with_currency(amount: f64, currency: &str) -> String {
    if !amount.is_finite() {
        return UNAVAILABLE.to_owned();
    }
    let digits = currency_decimals(currency);
    let magnitude = round_half_even(amount.abs(), digits);
    let formatted = group_thousands(&format!("{magnitude:.digits$}"));
    let sign = match rounded_pnl_sign(amount, currency) {
        PnlSign::Profit => "+",
        PnlSign::Loss => "\u{2212}",
        _ => "",
    };
    if currency.is_empty() {
        format!("{sign}{formatted}")
    } else {
        format!("{sign}{formatted} {currency}")
    }
}

/// Formats live/stale unrealized P&L for the compact entry label.
pub fn format_pnl(state: PnlState, currency: &str, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    match state {
        PnlState::Live(amount) => format_money_with_currency(amount, currency),
        PnlState::Stale(_) => tr!("Stale").to_owned(),
        PnlState::Unavailable => UNAVAILABLE.to_owned(),
    }
}

/// Formats projected P&L for a confirmed stop or target label.
pub fn format_projected_pnl(projected: Option<f64>, currency: &str, privacy: bool) -> String {
    if privacy {
        return PRIVACY_MASK.to_owned();
    }
    match projected {
        Some(amount) if amount.is_finite() => format_money_with_currency(amount, currency),
        _ => UNAVAILABLE.to_owned(),
    }
}

/// Formats a signed percent distance: `+1.85%`, `−0.92%`, `0.00%`.
pub fn format_distance_percent(percent: f64) -> String {
    if !percent.is_finite() {
        return UNAVAILABLE.to_owned();
    }
    let rounded = round_half_even(percent, 2);
    if rounded.abs() < 0.005 {
        "0.00%".to_owned()
    } else if rounded > 0.0 {
        format!("+{:.2}%", rounded.abs())
    } else {
        format!("{MINUS}{:.2}%", rounded.abs())
    }
}

/// Formats signed ticks distance using localized plural forms: `+24 ticks`, `−1 tick`, `0 ticks`.
pub fn format_distance_ticks(ticks: f64) -> String {
    if !ticks.is_finite() {
        return UNAVAILABLE.to_owned();
    }
    let near_int = (ticks - ticks.round()).abs() < 0.05;
    if near_int {
        let whole = ticks.round() as i64;
        let abs = whole.unsigned_abs();
        if whole == 0 {
            tr_n!(0u64, "{count} tick", "{count} ticks")
        } else if whole > 0 {
            let mag = tr_n!(abs, "{count} tick", "{count} ticks");
            format!("+{mag}")
        } else {
            let mag = tr_n!(abs, "{count} tick", "{count} ticks");
            format!("{MINUS}{mag}")
        }
    } else {
        let rounded = round_half_even(ticks, 1);
        let mag = format!("{:.1}", rounded.abs());
        if rounded > 0.0 {
            let signed = format!("+{mag}");
            tr!("{ticks} ticks", ticks = signed)
        } else if rounded < 0.0 {
            let signed = format!("{MINUS}{mag}");
            tr!("{ticks} ticks", ticks = signed)
        } else {
            tr_n!(0u64, "{count} tick", "{count} ticks")
        }
    }
}

/// Formats the compact distance tooltip shown above an inspected stop, target, or entry level.
pub fn format_inspection_tooltip(
    level_prefix: &str,
    price_text: &str,
    distance: Option<LevelDistance>,
    stale: bool,
    read_only_note: Option<&str>,
) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(4);
    if !level_prefix.is_empty() {
        parts.push(format!("{level_prefix} {price_text}"));
    } else {
        parts.push(price_text.to_owned());
    }
    if stale {
        parts.push(tr!("Stale quote").to_owned());
    } else if let Some(dist) = distance {
        parts.push(format_distance_percent(dist.favorable_percent));
        if let Some(ticks) = dist.favorable_ticks {
            parts.push(format_distance_ticks(ticks));
        }
    }
    if let Some(note) = read_only_note {
        parts.push(note.to_owned());
    }
    parts.join(" · ")
}
