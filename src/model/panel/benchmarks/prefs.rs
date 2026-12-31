//! Per-item, per-category, and per-industry hide/show preferences for Benchmarks & Commodities.
//! Persisted locally in SQLite under `benchmarks.prefs.v1`.

use super::{BenchmarkSeries, Horizon, Industry, category_key};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// SQLite setting key for user hide/show preferences and visible horizon columns.
pub const BENCHMARKS_PREFS_KEY: &str = "benchmarks.prefs.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BenchmarkPrefs {
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden_series: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden_categories: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden_industries: BTreeSet<Industry>,
    #[serde(default = "default_horizons")]
    pub visible_horizons: Vec<Horizon>,
}

fn default_horizons() -> Vec<Horizon> {
    Horizon::ALL.to_vec()
}

impl Default for BenchmarkPrefs {
    fn default() -> Self {
        Self {
            hidden_series: BTreeSet::new(),
            hidden_categories: BTreeSet::new(),
            hidden_industries: BTreeSet::new(),
            visible_horizons: default_horizons(),
        }
    }
}

impl BenchmarkPrefs {
    /// Whether `series` is hidden directly, via its category, or via its industry.
    pub fn is_series_hidden(&self, series: &BenchmarkSeries) -> bool {
        self.hidden_industries.contains(&series.industry)
            || self
                .hidden_categories
                .contains(&category_key(series.industry, series.category))
            || self.hidden_series.contains(series.id)
    }

    pub fn is_industry_hidden(&self, industry: Industry) -> bool {
        self.hidden_industries.contains(&industry)
    }

    pub fn hide_series(&mut self, id: &str) -> bool {
        self.hidden_series.insert(id.to_owned())
    }

    pub fn show_series(&mut self, id: &str) -> bool {
        self.hidden_series.remove(id)
    }

    pub fn hide_category(&mut self, industry: Industry, category: &str) -> bool {
        self.hidden_categories
            .insert(category_key(industry, category))
    }

    pub fn show_category(&mut self, industry: Industry, category: &str) -> bool {
        self.hidden_categories
            .remove(&category_key(industry, category))
    }

    pub fn hide_industry(&mut self, industry: Industry) -> bool {
        self.hidden_industries.insert(industry)
    }

    pub fn show_industry(&mut self, industry: Industry) -> bool {
        self.hidden_industries.remove(&industry)
    }

    /// Total number of catalog series currently hidden (either directly or via category/industry).
    pub fn hidden_series_count(&self, catalog: &[BenchmarkSeries]) -> usize {
        catalog.iter().filter(|s| self.is_series_hidden(s)).count()
    }

    /// Total number of commodity series currently hidden.
    pub fn hidden_commodities_count(&self, catalog: &[BenchmarkSeries]) -> usize {
        catalog
            .iter()
            .filter(|s| s.is_commodity() && self.is_series_hidden(s))
            .count()
    }

    /// Restores every hidden industry, category, and series.
    pub fn restore_all(&mut self) -> bool {
        let changed = !self.hidden_series.is_empty()
            || !self.hidden_categories.is_empty()
            || !self.hidden_industries.is_empty();
        self.hidden_series.clear();
        self.hidden_categories.clear();
        self.hidden_industries.clear();
        changed
    }
}
