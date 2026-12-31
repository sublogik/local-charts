//! Pure domain model for the Futures Term Structure & Contract Curve grid panel
//! (`PanelKind::Futures`).
//!
//! Combines institutional contract specs ([`catalog`]), deterministic expiry schedules,
//! forward-curve term-structure math ([`math`]), sortable contract rows, and persisted settings.

pub mod catalog;
pub mod math;
#[cfg(test)]
mod tests;

pub use catalog::{
    FuturesCategory, FuturesRootSpec, generate_expiries, month_short_label,
    resolve_root_from_symbol, root_by_code,
};
pub use math::{
    CalendarSpread, TermStructureState, annualized_roll_yield, classify_term_structure,
    compute_calendar_spread, format_signed_pct, format_signed_spread,
};

use jiff::{Timestamp, civil::Date};
use local_charts_market_core::market::futures::CloseBasis;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Persisted `Panel.settings` key for `PanelKind::Futures`.
pub const FUTURES_SETTINGS_KEY: &str = "futures";

/// Number of forward expiry tenors (`M1..M6`) displayed along the curve.
pub const DEFAULT_TENOR_COUNT: usize = 6;

/// Sortable columns of the Futures contract chain table.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FuturesSortColumn {
    #[default]
    Expiry,
    Price,
    ChangePct,
    SpreadVsFront,
    DaysToExpiry,
    Volume,
}

/// Sort direction for the Futures contract table.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}

impl SortDir {
    pub fn flip(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

/// User preferences persisted in `Panel.settings`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FuturesSettings {
    /// Selected root code (`"ES"`, `"CL"`, `"GC"`, etc.).
    pub root: String,
    /// Preferred close basis display tag (`LastTrade` vs `Settlement`).
    pub price_basis: CloseBasis,
    /// Whether the forward curve mini-chart is expanded on compact slots.
    pub show_curve: bool,
    pub sort_col: FuturesSortColumn,
    pub sort_dir: SortDir,
}

impl Default for FuturesSettings {
    fn default() -> Self {
        Self {
            root: "ES".to_owned(),
            price_basis: CloseBasis::LastTrade,
            show_curve: true,
            sort_col: FuturesSortColumn::Expiry,
            sort_dir: SortDir::Asc,
        }
    }
}

/// Quote data passed into [`FuturesCurveSnapshot::build`] for one symbol (continuous or dated).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContractQuoteInput {
    pub price: Option<f64>,
    pub change_pct: Option<f64>,
    pub volume: Option<f64>,
    pub basis: Option<CloseBasis>,
}

/// One dated contract row in the Futures term-structure table and forward curve.
#[derive(Clone, Debug, PartialEq)]
pub struct FuturesContractRow {
    pub tenor_index: usize,
    pub tenor_label: String,
    pub local_symbol: String,
    pub yahoo_symbol: String,
    pub month_label: String,
    pub expiry: Date,
    pub days_to_expiry: i32,
    pub days_to_roll: i32,
    pub roll_soon: bool,
    pub is_front: bool,
    pub last_price: Option<f64>,
    pub change_pct: Option<f64>,
    pub spread_vs_front: Option<f64>,
    pub annualized_vs_front_pct: Option<f64>,
    pub volume: Option<f64>,
    pub price_basis: CloseBasis,
}

/// Complete immutable snapshot rendered by `ui::panel::futures`.
#[derive(Clone, Debug, PartialEq)]
pub struct FuturesCurveSnapshot {
    pub spec: &'static FuturesRootSpec,
    pub as_of_date: Date,
    pub continuous_price: Option<f64>,
    pub continuous_change_pct: Option<f64>,
    pub contracts: Vec<FuturesContractRow>,
    pub state: TermStructureState,
    pub front_spread: Option<CalendarSpread>,
    /// Price spread between front (`M1`) and farthest quoted tenor on the curve.
    pub curve_slope: Option<CalendarSpread>,
    pub quoted_count: usize,
}

impl FuturesCurveSnapshot {
    /// Builds a complete term-structure snapshot for `spec` as of `now_ms` from whatever live or
    /// seeded quotes exist in `quotes` (keyed by Yahoo symbol such as `"ES=F"` or `"ESH27.CME"`).
    pub fn build(
        spec: &'static FuturesRootSpec,
        now_ms: i64,
        quotes: &HashMap<String, ContractQuoteInput>,
        preferred_basis: CloseBasis,
    ) -> Self {
        let today = utc_date_from_ms(now_ms);
        let scheduled = generate_expiries(spec, today, DEFAULT_TENOR_COUNT);

        let cont = quotes.get(spec.yahoo_continuous).copied().unwrap_or_default();
        let continuous_price = cont.price.filter(|p| p.is_finite());
        let continuous_change_pct = cont.change_pct.filter(|p| p.is_finite());

        // Resolve each scheduled contract's quote; M1 falls back to continuous price if the dated
        // front contract quote hasn't arrived yet (common on Yahoo outside regular session).
        let mut raw_prices: Vec<Option<f64>> = Vec::with_capacity(scheduled.len());
        let mut raw_inputs: Vec<ContractQuoteInput> = Vec::with_capacity(scheduled.len());
        for (idx, item) in scheduled.iter().enumerate() {
            let mut input = quotes.get(&item.yahoo_symbol).copied().unwrap_or_default();
            if idx == 0 && input.price.filter(|p| p.is_finite()).is_none() {
                input.price = continuous_price;
                if input.change_pct.is_none() {
                    input.change_pct = continuous_change_pct;
                }
                if input.volume.is_none() {
                    input.volume = cont.volume;
                }
                if input.basis.is_none() {
                    input.basis = cont.basis;
                }
            }
            raw_prices.push(input.price.filter(|p| p.is_finite()));
            raw_inputs.push(input);
        }

        let front_price = raw_prices.first().copied().flatten();
        let front_dte = scheduled
            .first()
            .map(|c| days_between(today, c.expiry))
            .unwrap_or(0);

        let mut contracts = Vec::with_capacity(scheduled.len());
        let mut quoted_count = 0usize;

        for (idx, item) in scheduled.iter().enumerate() {
            let input = raw_inputs[idx];
            let price = raw_prices[idx];
            if price.is_some() {
                quoted_count += 1;
            }
            let dte = days_between(today, item.expiry);
            let days_to_roll = (dte - i32::from(spec.roll_lead_days)).max(0);
            let roll_soon = idx == 0 && dte >= 0 && days_to_roll <= 5;
            let spread_vs_front = if idx == 0 {
                price.map(|_| 0.0)
            } else {
                match (front_price, price) {
                    (Some(m1), Some(px)) => {
                        let s = px - m1;
                        s.is_finite().then_some(s)
                    }
                    _ => None,
                }
            };
            let annualized_vs_front_pct = if idx == 0 {
                None
            } else {
                match (front_price, price) {
                    (Some(m1), Some(px)) => annualized_roll_yield(m1, px, dte - front_dte),
                    _ => None,
                }
            };
            let basis = input.basis.unwrap_or(preferred_basis);
            let month_label = format!(
                "{} {:02}",
                month_short_label(item.delivery_month),
                item.delivery_year.rem_euclid(100)
            );
            contracts.push(FuturesContractRow {
                tenor_index: idx,
                tenor_label: format!("M{}", idx + 1),
                local_symbol: item.local_symbol.clone(),
                yahoo_symbol: item.yahoo_symbol.clone(),
                month_label,
                expiry: item.expiry,
                days_to_expiry: dte,
                days_to_roll,
                roll_soon,
                is_front: idx == 0,
                last_price: price,
                change_pct: input.change_pct.filter(|c| c.is_finite()),
                spread_vs_front,
                annualized_vs_front_pct,
                volume: input.volume.filter(|v| v.is_finite() && *v >= 0.0),
                price_basis: basis,
            });
        }

        // Front calendar spread M1 -> M2 (or first two quoted contracts if M2 is absent).
        let quoted_indices: Vec<usize> = contracts
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.last_price.is_some().then_some(i))
            .collect();

        let front_spread = if quoted_indices.len() >= 2 {
            let i0 = quoted_indices[0];
            let i1 = quoted_indices[1];
            let c0 = &contracts[i0];
            let c1 = &contracts[i1];
            compute_calendar_spread(
                c0.tenor_label.clone(),
                c1.tenor_label.clone(),
                c0.last_price.unwrap(),
                c1.last_price.unwrap(),
                c1.days_to_expiry - c0.days_to_expiry,
            )
        } else {
            None
        };

        let curve_slope = if quoted_indices.len() >= 2 {
            let i0 = quoted_indices[0];
            let il = *quoted_indices.last().unwrap();
            let c0 = &contracts[i0];
            let cl = &contracts[il];
            compute_calendar_spread(
                c0.tenor_label.clone(),
                cl.tenor_label.clone(),
                c0.last_price.unwrap(),
                cl.last_price.unwrap(),
                cl.days_to_expiry - c0.days_to_expiry,
            )
        } else {
            None
        };

        let state = match (&front_spread, &curve_slope) {
            (Some(fs), _) => {
                let near = contracts[quoted_indices[0]].last_price;
                let far = contracts[quoted_indices[1]].last_price;
                classify_term_structure(near, far, fs.annualized_roll_yield_pct)
            }
            _ => TermStructureState::Flat,
        };

        Self {
            spec,
            as_of_date: today,
            continuous_price,
            continuous_change_pct,
            contracts,
            state,
            front_spread,
            curve_slope,
            quoted_count,
        }
    }

    /// Returns row indices sorted by `col` and `dir` (missing values always sink to the bottom).
    pub fn sorted_indices(&self, col: FuturesSortColumn, dir: SortDir) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.contracts.len()).collect();
        indices.sort_by(|&a, &b| {
            let ca = &self.contracts[a];
            let cb = &self.contracts[b];
            let ord = match col {
                FuturesSortColumn::Expiry => ca.expiry.cmp(&cb.expiry),
                FuturesSortColumn::DaysToExpiry => ca.days_to_expiry.cmp(&cb.days_to_expiry),
                FuturesSortColumn::Price => cmp_opt_f64(ca.last_price, cb.last_price, dir),
                FuturesSortColumn::ChangePct => cmp_opt_f64(ca.change_pct, cb.change_pct, dir),
                FuturesSortColumn::SpreadVsFront => {
                    cmp_opt_f64(ca.spread_vs_front, cb.spread_vs_front, dir)
                }
                FuturesSortColumn::Volume => cmp_opt_f64(ca.volume, cb.volume, dir),
            };
            let directed = match col {
                FuturesSortColumn::Expiry | FuturesSortColumn::DaysToExpiry => match dir {
                    SortDir::Asc => ord,
                    SortDir::Desc => ord.reverse(),
                },
                _ => ord,
            };
            directed.then_with(|| ca.tenor_index.cmp(&cb.tenor_index))
        });
        indices
    }
}

fn cmp_opt_f64(a: Option<f64>, b: Option<f64>, dir: SortDir) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Some(x), Some(y)) => {
            let ord = x.total_cmp(&y);
            match dir {
                SortDir::Asc => ord,
                SortDir::Desc => ord.reverse(),
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

pub fn utc_date_from_ms(now_ms: i64) -> Date {
    Timestamp::from_millisecond(now_ms)
        .map(|ts| jiff::tz::TimeZone::UTC.to_datetime(ts).date())
        .unwrap_or_else(|_| Date::constant(2026, 12, 31))
}

fn days_between(start: Date, end: Date) -> i32 {
    end.since(start).map(|span| span.get_days()).unwrap_or(0)
}
