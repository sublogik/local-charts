//! Pure historical evolution math, downsampling, normalized overlays, and formula spread evaluation.
//!
//! Guarantees zero NaN/Inf across every output, cadence-aware horizon gating (`7D = None` on
//! monthly data), and clean inception cutoff (`None` when history does not reach a horizon).

use super::{Cadence, FormulaKind, Horizon};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One historical observation at UTC Gregorian day number (`calendar::days_from_civil`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DataPoint {
    pub day: i64,
    pub value: f64,
}

/// Chronologically sorted, deduplicated, strictly finite time series.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SeriesHistory {
    pub points: Vec<DataPoint>,
    pub updated_day: Option<i64>,
    pub fetched_at_ms: i64,
}

impl SeriesHistory {
    /// Constructs a clean, sorted, deduplicated history, dropping any non-finite observations.
    pub fn from_unsorted(raw: impl IntoIterator<Item = DataPoint>, fetched_at_ms: i64) -> Self {
        let mut by_day: BTreeMap<i64, f64> = BTreeMap::new();
        for pt in raw {
            if pt.value.is_finite() {
                by_day.insert(pt.day, pt.value);
            }
        }
        let points: Vec<DataPoint> = by_day
            .into_iter()
            .map(|(day, value)| DataPoint { day, value })
            .collect();
        let updated_day = points.last().map(|p| p.day);
        Self {
            points,
            updated_day,
            fetched_at_ms,
        }
    }

    pub fn latest(&self) -> Option<DataPoint> {
        self.points.last().copied()
    }

    pub fn earliest(&self) -> Option<DataPoint> {
        self.points.first().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
}

/// Computed percentage changes for all 10 horizons (`7D | 1M | 3M | 6M | 1Y | 3Y | 5Y | 7Y | 10Y | All`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Evolution {
    pub values: [Option<f64>; 10],
}

impl Evolution {
    pub const fn empty() -> Self {
        Self { values: [None; 10] }
    }

    pub const fn get(&self, horizon: Horizon) -> Option<f64> {
        self.values[horizon.index()]
    }
}

/// Maximum allowable gap (in days) between the exact target date and the observation used for
/// comparison. Prevents a short history from falsely populating a longer horizon.
const fn tolerance_days(cadence: Cadence, horizon_days: i64) -> i64 {
    match cadence {
        Cadence::Live | Cadence::Daily => {
            if horizon_days <= 14 {
                3
            } else if horizon_days <= 95 {
                7
            } else {
                15
            }
        }
        Cadence::Weekly => {
            if horizon_days <= 14 {
                3
            } else {
                10
            }
        }
        Cadence::Monthly => 22,
    }
}

/// Computes evolution across all 10 horizons (`7D..10Y`, `All`).
///
/// Rules:
/// - Monthly series return `None` for `7D`.
/// - If series inception is newer than `latest.day - horizon_days + tolerance`, returns `None`.
/// - Finds the observation closest to `target_day = latest.day - horizon_days` (preferring on or
///   before `target_day` within tolerance) and computes `((latest - base) / base.abs()) * 100.0`.
/// - Never produces `NaN` or `Inf` (zero base returns `None`).
pub fn compute_evolution(history: &SeriesHistory, cadence: Cadence) -> Evolution {
    let mut out = Evolution::empty();
    let Some(latest) = history.latest() else {
        return out;
    };
    if !latest.value.is_finite() || history.points.len() < 2 {
        return out;
    }

    for horizon in Horizon::ALL {
        if !cadence.supports_horizon(horizon) {
            continue;
        }
        let base = match horizon.days() {
            None => history.earliest().filter(|p| p.day < latest.day),
            Some(days) => {
                let target = latest.day - days;
                let tol = tolerance_days(cadence, days);
                // Must actually have history reaching back to at least `target + tol` (inception check).
                let earliest = history.earliest().unwrap();
                if earliest.day > target + tol {
                    None
                } else {
                    find_reference_point(&history.points, target, tol, latest.day)
                }
            }
        };
        if let Some(base_pt) = base
            && let Some(pct) = pct_change(base_pt.value, latest.value)
        {
            out.values[horizon.index()] = Some(pct);
        }
    }
    out
}

fn find_reference_point(
    points: &[DataPoint],
    target_day: i64,
    tol_days: i64,
    latest_day: i64,
) -> Option<DataPoint> {
    let idx = points.partition_point(|p| p.day <= target_day);
    let before = idx.checked_sub(1).map(|i| points[i]);
    let after = points.get(idx).copied().filter(|p| p.day < latest_day);

    // Prefer the most recent point on or before `target_day` if within tolerance.
    if let Some(b) = before
        && target_day - b.day <= tol_days
    {
        return Some(b);
    }
    // Otherwise allow the first point slightly after `target_day` if strictly within tolerance.
    if let Some(a) = after
        && a.day - target_day <= tol_days
    {
        return Some(a);
    }
    None
}

/// Safe finite percentage change; returns `None` when `base` is zero or either operand is non-finite.
pub fn pct_change(base: f64, current: f64) -> Option<f64> {
    if !base.is_finite() || !current.is_finite() || base.abs() < 1e-12 {
        return None;
    }
    let pct = ((current - base) / base.abs()) * 100.0;
    pct.is_finite().then_some(pct)
}

/// Downsamples the trailing points of a series for crisp inline sparklines.
pub fn sparkline_points(history: &SeriesHistory, max_points: usize) -> Vec<f64> {
    if history.points.is_empty() || max_points == 0 {
        return Vec::new();
    }
    // Show roughly the most recent 1Y window when history is deep, else full history.
    let latest_day = history.points.last().unwrap().day;
    let cutoff = latest_day - 365;
    let start_idx = history.points.partition_point(|p| p.day < cutoff);
    let slice = if history.points.len() - start_idx >= 6 {
        &history.points[start_idx..]
    } else {
        &history.points[..]
    };
    if slice.len() <= max_points {
        return slice.iter().map(|p| p.value).collect();
    }
    let step = (slice.len() - 1) as f64 / (max_points - 1).max(1) as f64;
    (0..max_points)
        .map(|i| {
            let idx = ((i as f64) * step).round() as usize;
            slice[idx.min(slice.len() - 1)].value
        })
        .collect()
}

/// Slices a series to the selected graph horizon (`1M`..`All`).
pub fn slice_for_horizon(history: &SeriesHistory, horizon: Horizon) -> Vec<DataPoint> {
    let Some(latest) = history.latest() else {
        return Vec::new();
    };
    match horizon.days() {
        None => history.points.clone(),
        Some(days) => {
            let cutoff = latest.day - days;
            let idx = history.points.partition_point(|p| p.day < cutoff);
            // Include the anchor point just before `cutoff` when available so the line reaches the left edge.
            let start = idx.saturating_sub(1);
            history.points[start..].to_vec()
        }
    }
}

/// One series prepared for multi-series normalized `%` comparison overlay in Graph view.
#[derive(Clone, Debug, PartialEq)]
pub struct NormalizedSeries {
    pub id: &'static str,
    pub label: &'static str,
    /// `(day, pct_change_from_window_start)`
    pub points: Vec<DataPoint>,
    pub latest_pct: Option<f64>,
}

/// Converts a sliced history into `% change from window start` for multi-series overlays.
pub fn normalize_to_pct(
    id: &'static str,
    label: &'static str,
    history: &SeriesHistory,
    horizon: Horizon,
) -> Option<NormalizedSeries> {
    let sliced = slice_for_horizon(history, horizon);
    let first = sliced.iter().find(|p| p.value.is_finite() && p.value.abs() >= 1e-12)?;
    let base = first.value;
    let points: Vec<DataPoint> = sliced
        .into_iter()
        .filter_map(|p| {
            let pct = pct_change(base, p.value)?;
            Some(DataPoint {
                day: p.day,
                value: pct,
            })
        })
        .collect();
    if points.is_empty() {
        return None;
    }
    let latest_pct = points.last().map(|p| p.value);
    Some(NormalizedSeries {
        id,
        label,
        points,
        latest_pct,
    })
}

/// Evaluates a verified commodity formula spread from its component Yahoo daily histories.
pub fn evaluate_formula(
    formula: FormulaKind,
    legs: &BTreeMap<&str, SeriesHistory>,
    fetched_at_ms: i64,
) -> Option<SeriesHistory> {
    let req = formula.legs();
    let maps: Vec<BTreeMap<i64, f64>> = req
        .iter()
        .map(|sym| {
            legs.get(sym)
                .map(|h| h.points.iter().map(|p| (p.day, p.value)).collect())
        })
        .collect::<Option<Vec<_>>>()?;
    if maps.is_empty() {
        return None;
    }
    let mut points = Vec::new();
    for (&day, &v0) in &maps[0] {
        let mut vals = Vec::with_capacity(maps.len());
        vals.push(v0);
        let mut complete = true;
        for m in &maps[1..] {
            if let Some(&v) = m.get(&day) {
                vals.push(v);
            } else {
                complete = false;
                break;
            }
        }
        if !complete {
            continue;
        }
        let result = match formula {
            FormulaKind::Crack321 => (2.0 * vals[0] * 42.0 + vals[1] * 42.0 - 3.0 * vals[2]) / 3.0,
            FormulaKind::WtiBrent => vals[0] - vals[1],
            FormulaKind::GoldSilver => {
                if vals[1].abs() < 1e-12 {
                    continue;
                }
                vals[0] / vals[1]
            }
            FormulaKind::CopperGold => {
                if vals[1].abs() < 1e-12 {
                    continue;
                }
                (vals[0] / vals[1]) * 1000.0
            }
            FormulaKind::SoybeanCrush => (vals[0] * 0.022 + vals[1] * 0.11) - (vals[2] / 100.0),
        };
        if result.is_finite() {
            points.push(DataPoint { day, value: result });
        }
    }
    if points.is_empty() {
        return None;
    }
    Some(SeriesHistory::from_unsorted(points, fetched_at_ms))
}

/// Formats a finite percentage evolution value (`+12.4%`, `-3.1%`, `0.0%`, or `—`).
/// Never prints signed zero (`-0.0%` or `+0.0%`).
pub fn format_pct(pct: Option<f64>) -> String {
    match pct {
        Some(v) if v.is_finite() => {
            if v.abs() < 0.05 {
                "0.0%".to_owned()
            } else if v.abs() >= 100.0 {
                format!("{v:+.0}%")
            } else {
                format!("{v:+.1}%")
            }
        }
        _ => "—".to_owned(),
    }
}
