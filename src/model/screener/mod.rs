//! Only the controls are persisted. Scan results always belong to the current session.
pub mod amount;
pub mod financial;
pub mod snapshot;
use degenview_market_core::DataSource;
use degenview_market_core::screener::Field;
use degenview_market_core::screener::{
    Candidate, Cap, Comparison, Filters, Metric, Preset, parse_list,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub const SOURCES: &[DataSource] = &[
    DataSource::Ibkr,
    DataSource::Schwab,
    DataSource::Massive,
    DataSource::Alpaca,
    DataSource::Yahoo,
];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum Section {
    #[default]
    Overview,
    Averages,
    Performance,
    Hours,
    All,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum Column {
    Ticker,
    Trend,
    Adr,
    Atr,
    Average,
    Relative,
    AtTime,
    Volume,
    Pre,
    Post,
    Cap,
    Price,
    PreChange,
    Change,
    #[default]
    Gain,
    Below,
    Gap,
    Rsi,
    Day,
    Closest,
    Level,
    Dollars,
    Percent,
    Sma(usize),
    #[serde(skip)]
    Study(Field),
    ReturnAt(usize),
}

/// A named screen is a reusable calculation and presentation. It never carries
/// the current provider, symbol universe, file path, or any scan results.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    pub preset: Preset,
    pub filters: Filters,
    pub selected_mas: u16,
    pub extended: bool,
    pub columns: Vec<Column>,
    pub section: Section,
}

impl Screen {
    pub fn capture(prefs: &Preferences, section: Section) -> Self {
        Self {
            preset: prefs.preset,
            filters: prefs.filters(),
            selected_mas: prefs.selected_mas,
            extended: prefs.extended,
            columns: prefs.columns.clone(),
            section,
        }
    }

    pub fn apply(&self, prefs: &mut Preferences) {
        prefs.preset = self.preset;
        prefs.selected_mas = self.selected_mas;
        prefs.extended = self.extended;
        prefs.columns.clone_from(&self.columns);
        prefs.set_filters(self.filters.clone());
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub source: DataSource,
    pub custom: bool,
    pub extended: bool,
    /// Only used to rank the already-loaded rows. Bits are D, W, M × 20, 50, 100, 200.
    pub selected_mas: u16,
    pub preset: Preset,
    pub columns: Vec<Column>,
    #[serde(skip)]
    pub saved: Arc<BTreeMap<String, Screen>>,
    pub overrides: HashMap<Preset, Filters>,
    /// Keep each source's universe separate. Changing source never forwards a ticker list.
    pub lists: HashMap<DataSource, String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            source: DataSource::Ibkr,
            custom: false,
            extended: true,
            selected_mas: degenview_market_core::screener::ALL_MAS,
            preset: Preset::SixMonths,
            columns: vec![],
            saved: Default::default(),
            overrides: HashMap::new(),
            lists: HashMap::new(),
        }
    }
}

impl Preferences {
    pub fn portable(&self) -> Self {
        Self {
            source: DataSource::Ibkr,
            lists: HashMap::new(),
            custom: false,
            // User-defined names are free text and stay local, as do symbol lists.
            saved: Default::default(),
            ..self.clone()
        }
    }
    pub fn restore_filters(&mut self, from: &Self) {
        self.preset = from.preset;
        self.selected_mas = from.selected_mas;
        self.extended = from.extended;
        self.overrides = from.overrides.clone();
        self.columns.clone_from(&from.columns);
    }
    pub fn same_request(&self, other: &Self) -> bool {
        self.source == other.source
            && self.custom == other.custom
            && self.extended == other.extended
            && self.preset == other.preset
            && self.filters() == other.filters()
            && (!self.using_list() || self.lists.get(&self.source) == other.lists.get(&self.source))
    }

    pub fn using_list(&self) -> bool {
        self.custom || self.source != DataSource::Ibkr
    }

    pub fn filters(&self) -> Filters {
        self.overrides
            .get(&self.preset)
            .cloned()
            .unwrap_or_else(|| self.preset.defaults())
    }

    pub fn set_filters(&mut self, new: Filters) {
        if new == self.preset.defaults() {
            self.overrides.remove(&self.preset);
        } else {
            self.overrides.insert(self.preset, new);
        }
    }

    pub fn clear_rules(&mut self) {
        let mut blank = self.preset.defaults();
        let ids: Vec<_> = blank.active(self.preset).map(|(id, _)| id).collect();
        for id in ids {
            blank.set(self.preset, id, None);
        }
        self.set_filters(blank);
        self.columns.clear();
    }

    pub fn candidates(&self, limit: usize) -> Result<Option<Vec<Candidate>>, Problem> {
        let filters = self.filters();
        if !filters.valid(self.preset) {
            return Err(Problem::Filters);
        }
        if !self.extended && filters.active(self.preset).any(|(id, _)| id.extended()) {
            return Err(Problem::Hours);
        }
        let cap = filters.rule(self.preset, Metric::MarketCap);
        if !self.using_list() {
            if cap.is_some_and(|f| f.comparison != Comparison::AtLeast || f.value <= 0.) {
                return Err(Problem::CapFloor);
            }
            return Ok(None);
        }
        let list = self.lists.get(&self.source).map_or("", String::as_str);
        let stocks = parse_list(list).map_err(Problem::Ticker)?;
        if stocks.is_empty() || stocks.len() > limit {
            return Err(Problem::Count);
        }
        if cap.is_some() && stocks.iter().any(|s| s.cap == Cap::Unknown) {
            return Err(Problem::Capitalization);
        }
        Ok(Some(stocks))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Problem {
    Hours,
    Filters,
    CapFloor,
    Ticker(String),
    Count,
    Capitalization,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_providers_never_forwards_tickers_and_missing_caps_are_explicit() {
        let mut prefs = Preferences::default();
        assert!(prefs.candidates(50).unwrap().is_none());
        prefs.source = DataSource::Alpaca;
        prefs.lists.insert(prefs.source, "AAA BBB".into());
        assert_eq!(prefs.candidates(50).unwrap_err(), Problem::Capitalization);
        let mut filters = prefs.filters();
        filters.cap_m = 0.0;
        prefs.set_filters(filters);
        assert_eq!(prefs.candidates(50).unwrap().unwrap().len(), 2);
        prefs.source = DataSource::Yahoo;
        assert_eq!(prefs.candidates(50).unwrap_err(), Problem::Count);
        prefs.preset = Preset::OneMonth;
        assert_eq!(prefs.filters(), Preset::OneMonth.defaults());
        let restored: Preferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(prefs, restored);
    }
}
