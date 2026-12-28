//! Deterministic US stock screens. Quote retrieval, pacing and rendering live with their
//! respective owners. Only the supplied series and the explicit session clock are used here.
mod averages;
mod criteria;
mod metrics;
mod technical;
pub use averages::{
    ALL_MAS, Distance, MaProximity, MovingAverages, PERIODS, ProximitySide, ProximityUnit,
};
pub use criteria::{Comparison, Field, Interval, MaRequirement, MaSelection, Metric, Rule};
pub use metrics::{Extended, Metrics, Performance};
pub use technical::{PATTERNS, candle_example};

use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum Preset {
    #[default]
    SixMonths,
    ThreeMonths,
    OneMonth,
    Leaders,
    Breakout,
    Gap,
    Pullback,
    Tight,
    Volume,
    Oversold,
    Liquid,
}

impl Preset {
    pub const ALL: [Self; 11] = [
        Self::SixMonths,
        Self::ThreeMonths,
        Self::OneMonth,
        Self::Leaders,
        Self::Breakout,
        Self::Gap,
        Self::Pullback,
        Self::Tight,
        Self::Volume,
        Self::Oversold,
        Self::Liquid,
    ];

    /// Performance and distance to high use the same calendar horizon.
    pub fn months(self) -> i64 {
        match self {
            Self::OneMonth => 1,
            Self::ThreeMonths | Self::Tight => 3,
            Self::Leaders => 12,
            _ => 6,
        }
    }

    pub fn defaults(self) -> Filters {
        let mut filters = Filters {
            price: 2.0,
            cap_m: 300.0,
            turnover_m: 2.0,
            adr: 0.0,
            gain: None,
            below_high: None,
            relative: 0.0,
            gap: 0.0,
            edits: Default::default(),
            repeats: Vec::new(),
            ma_proximity: Default::default(),
            ma_selection: None,
        };
        match self {
            Self::SixMonths | Self::ThreeMonths | Self::OneMonth => {
                filters.adr = 5.0;
                filters.below_high = Some(30.0);
                filters.gain = Some(match self {
                    Self::OneMonth => 25.0,
                    Self::ThreeMonths => 50.0,
                    _ => 100.0,
                });
            }
            Self::Leaders => {
                filters.below_high = Some(5.0);
                filters.gain = Some(0.0);
            }
            Self::Breakout => filters.relative = 1.5,
            Self::Gap => {
                filters.gap = 10.0;
                filters.relative = 1.5;
            }
            Self::Tight => {
                filters.gain = Some(20.0);
                filters.below_high = Some(15.0);
            }
            Self::Volume => filters.relative = 2.0,
            Self::Oversold | Self::Liquid | Self::Pullback => {}
        }
        filters
    }
}
/// Thresholds in USD, millions of USD, percentage points, or multiples as indicated.
/// Zero switches off a non-negative minimum. Optional filters distinguish zero from off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filters {
    pub price: f64,
    pub cap_m: f64,
    pub turnover_m: f64,
    pub adr: f64,
    pub gain: Option<f64>,
    pub below_high: Option<f64>,
    pub relative: f64,
    pub gap: f64,
    /// Per-preset edits take precedence over the original saved thresholds.
    /// An explicit None disables a default filter, including a pattern.
    #[serde(
        default,
        with = "saved_rules",
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    edits: std::collections::BTreeMap<Metric, Option<Rule>>,
    /// Additional instances of a field at distinct periods. Missing on older workspaces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    repeats: Vec<(Metric, Rule)>,
    /// Optional unit/side override per `Metric::MaDistance` index (`0..12`). Default is unsigned
    /// percent distance, matching legacy saved workspaces.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    ma_proximity: std::collections::BTreeMap<u16, MaProximity>,
    /// One grouped rule with its own levels and distance mode, independent of column visibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ma_selection: Option<MaSelection>,
}

// JSON object keys cannot represent a parameterized metric. A list of pairs
// keeps numeric and financial filters in the same, versioned preference.
mod saved_rules {
    use super::*;
    use std::collections::BTreeMap;
    type Edits = BTreeMap<Metric, Option<Rule>>;
    pub fn serialize<S: serde::Serializer>(map: &Edits, s: S) -> Result<S::Ok, S::Error> {
        map.iter().collect::<Vec<_>>().serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Edits, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Pairs(Vec<(Metric, Option<Rule>)>),
            Legacy(Edits),
        }
        Ok(match Wire::deserialize(d)? {
            Wire::Pairs(p) => p.into_iter().collect(),
            Wire::Legacy(old) => old,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cap {
    /// A company value supplied in millions of dollars.
    Millions(f64),
    /// A provider guarantees this floor without returning the company's capitalization.
    AtLeast(f64),
    Unknown,
}

impl Cap {
    pub fn value(self) -> Option<f64> {
        match self {
            Self::Millions(v) | Self::AtLeast(v) => Some(v),
            Self::Unknown => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub ticker: String,
    pub name: String,
    pub cap: Cap,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub stock: Candidate,
    pub data: Metrics,
    pub extended: Extended,
}

/// A local list for sources that do not have an equity scanner. A caller can supply
/// its own market caps in USD millions (e.g. "AAA:450 BBB:2800"). Never assume a cap.
pub fn parse_list(text: &str) -> Result<Vec<Candidate>, String> {
    let mut stocks = Vec::new();
    let mut tickers = std::collections::BTreeSet::new();
    for entry in text
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|v| !v.is_empty())
    {
        let (name, cap) = match entry.split_once(':') {
            None => (entry, Cap::Unknown),
            Some((name, value)) => {
                let cap = value
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .ok_or_else(|| entry.to_string())?;
                (name, Cap::Millions(cap))
            }
        };
        let ticker = name.to_ascii_uppercase();
        if ticker.is_empty()
            || ticker.len() > 12
            || !ticker.as_bytes()[0].is_ascii_alphabetic()
            || !ticker
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
        {
            return Err(entry.to_string());
        }
        if tickers.insert(ticker.clone()) {
            stocks.push(Candidate {
                ticker,
                name: String::new(),
                cap,
            });
        }
    }
    Ok(stocks)
}
