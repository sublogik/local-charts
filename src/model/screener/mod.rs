//! Only the controls are persisted. Scan results always belong to the current session.
pub mod amount;
pub mod financial;
pub mod place;
pub mod snapshot;
use crate::model::watchlist::{EntryId, Watchlist};
use local_charts_market_core::DataSource;
use local_charts_market_core::screener::Field;
use local_charts_market_core::screener::{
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
    MatchingMas,
    Sma(usize),
    #[serde(skip)]
    Study(Field),
    ReturnAt(usize),
}

/// Only local preferences hold pointers into the saved library. A portable screen
/// may include its view settings but never the names of other screens.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum PinnedScreen {
    Preset(Preset),
    Saved(String),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum TileSize {
    #[default]
    Equal,
    Volume,
    Turnover,
    MarketCap,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum TileColor {
    #[default]
    Change,
    PreMarket,
    Performance,
    Gap,
    RelativeVolume,
    ClosestMa,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Heatmap {
    pub visible: bool,
    pub size: TileSize,
    pub color: TileColor,
    pub alternative_palette: bool,
}

/// A named screen is a reusable calculation and presentation. It never carries
/// the current provider, symbol universe, file path, or any scan results.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    #[serde(default)]
    pub heatmap: Heatmap,
    pub preset: Preset,
    pub filters: Filters,
    pub selected_mas: u16,
    pub extended: bool,
    pub columns: Vec<Column>,
    pub section: Section,
    #[serde(default)]
    pub sort_column: Option<Column>,
    #[serde(default)]
    pub sort_ascending: Option<bool>,
    #[serde(default)]
    pub ma_dollars: bool,
}

impl Screen {
    pub fn capture(prefs: &Preferences, section: Section) -> Self {
        let filters = prefs.filters();
        let persist_sort = match prefs.sort_column {
            Some(Column::Study(_)) => false,
            Some(Column::MatchingMas) => filters.ma_selection().is_some(),
            _ => true,
        };
        Self {
            preset: prefs.preset,
            heatmap: prefs.heatmap,
            filters,
            selected_mas: prefs.selected_mas,
            extended: prefs.extended,
            columns: prefs.columns.clone(),
            section,
            sort_column: persist_sort.then_some(prefs.sort_column).flatten(),
            sort_ascending: persist_sort.then_some(prefs.sort_ascending).flatten(),
            ma_dollars: prefs.ma_dollars,
        }
    }

    pub fn apply(&self, prefs: &mut Preferences) {
        prefs.preset = self.preset;
        prefs.heatmap = self.heatmap;
        prefs.selected_mas = self.selected_mas;
        prefs.extended = self.extended;
        prefs.columns.clone_from(&self.columns);
        prefs.sort_column = self.sort_column;
        prefs.sort_ascending = self.sort_ascending;
        prefs.ma_dollars = self.ma_dollars;
        prefs.set_filters(self.filters.clone());
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub pinned_screens: Vec<PinnedScreen>,
    pub flash_changes: bool,
    pub heatmap: Heatmap,
    pub source: DataSource,
    pub custom: bool,
    pub extended: bool,
    /// Only used to rank the already-loaded rows. Bits are D, W, M × 20, 50, 100, 200.
    pub selected_mas: u16,
    /// Rank "Closest MA" by absolute dollar distance instead of percentage distance.
    #[serde(default)]
    pub ma_dollars: bool,
    #[serde(default)]
    pub sort_column: Option<Column>,
    #[serde(default)]
    pub sort_ascending: Option<bool>,
    pub preset: Preset,
    pub columns: Vec<Column>,
    #[serde(skip)]
    pub saved: Arc<BTreeMap<String, Screen>>,
    pub overrides: HashMap<Preset, Filters>,
    /// Keep each source's universe separate. Changing source never forwards a ticker list.
    pub lists: HashMap<DataSource, String>,
    /// Local identity only. A scan never re-routes a watchlist item to a different feed.
    pub watchlist: Option<EntryId>,
    pub watchlist_page: usize,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            pinned_screens: Vec::new(),
            flash_changes: false,
            heatmap: Heatmap::default(),
            source: DataSource::Ibkr,
            custom: false,
            extended: true,
            selected_mas: local_charts_market_core::screener::ALL_MAS,
            ma_dollars: false,
            sort_column: None,
            sort_ascending: None,
            preset: Preset::SixMonths,
            columns: vec![],
            saved: Default::default(),
            overrides: HashMap::new(),
            lists: HashMap::new(),
            watchlist: None,
            watchlist_page: 0,
        }
    }
}

impl Preferences {
    pub fn portable(&self) -> Self {
        Self {
            source: DataSource::Ibkr,
            lists: HashMap::new(),
            watchlist: None,
            watchlist_page: 0,
            custom: false,
            pinned_screens: Vec::new(),
            // User-defined names are free text and stay local, as do symbol lists.
            saved: Default::default(),
            ..self.clone()
        }
    }
    pub fn restore_filters(&mut self, from: &Self) {
        self.preset = from.preset;
        self.heatmap = from.heatmap;
        self.flash_changes = from.flash_changes;
        self.selected_mas = from.selected_mas;
        self.ma_dollars = from.ma_dollars;
        self.sort_column = from.sort_column;
        self.sort_ascending = from.sort_ascending;
        self.extended = from.extended;
        self.overrides = from.overrides.clone();
        self.columns.clone_from(&from.columns);
    }
    pub fn toggle_screen_pin(&mut self, pin: PinnedScreen) {
        if self.pinned_screens.contains(&pin) {
            self.pinned_screens.retain(|existing| existing != &pin);
        } else {
            self.pinned_screens.insert(0, pin);
        }
    }

    pub fn same_request(&self, other: &Self) -> bool {
        self.source == other.source
            && self.custom == other.custom
            && self.extended == other.extended
            && self.preset == other.preset
            && self.filters() == other.filters()
            && self.watchlist == other.watchlist
            && self.watchlist_page == other.watchlist_page
            && (self.watchlist.is_some()
                || !self.using_list()
                || self.lists.get(&self.source) == other.lists.get(&self.source))
    }

    pub fn using_list(&self) -> bool {
        self.watchlist.is_some() || self.custom || self.source != DataSource::Ibkr
    }

    pub fn filters(&self) -> Filters {
        self.overrides
            .get(&self.preset)
            .cloned()
            .unwrap_or_else(|| self.preset.defaults())
    }

    pub fn set_filters(&mut self, new: Filters) {
        if self.sort_column == Some(Column::MatchingMas) && new.ma_selection().is_none() {
            self.sort_column = None;
            self.sort_ascending = None;
        }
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

    /// The same page and cap check serves the Run control and the worker handoff.
    pub fn watchlist_symbols<'a>(
        &self,
        limit: usize,
        preview: Option<&'a WatchlistPreview>,
        filters: &Filters,
    ) -> Result<&'a [String], Problem> {
        let items = preview
            .filter(|v| Some(v.id) == self.watchlist && v.source == self.source)
            .map(|v| v.page(self.watchlist_page, limit))
            .filter(|v| !v.is_empty())
            .ok_or(Problem::Watchlist)?;
        if filters.rule(self.preset, Metric::MarketCap).is_some() {
            return Err(Problem::WatchlistCap);
        }
        Ok(items)
    }

    pub fn candidates(
        &self,
        limit: usize,
        preview: Option<&WatchlistPreview>,
    ) -> Result<Option<Vec<Candidate>>, Problem> {
        let filters = self.filters();
        if !filters.valid(self.preset) {
            return Err(Problem::Filters);
        }
        if !self.extended && filters.active(self.preset).any(|(id, _)| id.extended()) {
            return Err(Problem::Hours);
        }
        if self.watchlist.is_some() {
            return Ok(Some(
                self.watchlist_symbols(limit, preview, &filters)?
                    .iter()
                    .map(|ticker| Candidate {
                        ticker: ticker.clone(),
                        name: String::new(),
                        cap: Cap::Unknown,
                    })
                    .collect(),
            ));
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

/// Computed on a list edit or a feed change. Filters, template exports and
/// portable settings never contain watchlist symbols or the local list ID.
#[derive(Clone, Debug)]
pub struct WatchlistPreview {
    pub id: EntryId,
    pub source: DataSource,
    updated: i64,
    entries: usize,
    pub eligible: Vec<String>,
    pub skipped: usize,
}

impl WatchlistPreview {
    pub fn new(list: &Watchlist, source: DataSource) -> Self {
        let mut eligible = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut total = 0;
        for entry in list.instruments() {
            total += 1;
            let instrument = &entry.instrument;
            if entry.card.is_some()
                || instrument.source != source
                || !source.is_us_stock(&instrument.symbol)
            {
                continue;
            }
            let ticker = instrument.symbol.to_ascii_uppercase();
            // Accept only one plain US ticker. Never reinterpret an opaque
            // contract id, class separator, derivative or name as a new stock.
            if parse_list(&ticker).is_ok_and(|v| v.len() == 1 && v[0].ticker == ticker)
                && seen.insert(ticker.clone())
            {
                eligible.push(ticker);
            }
        }
        Self {
            id: list.id,
            source,
            updated: list.updated_at_ms,
            entries: list.entries.len(),
            skipped: total - eligible.len(),
            eligible,
        }
    }

    pub fn current(&self, list: &Watchlist, source: DataSource) -> bool {
        self.id == list.id
            && self.source == source
            && self.updated == list.updated_at_ms
            && self.entries == list.entries.len()
    }

    pub fn page(&self, page: usize, limit: usize) -> &[String] {
        let start = page.saturating_mul(limit).min(self.eligible.len());
        let end = start.saturating_add(limit).min(self.eligible.len());
        &self.eligible[start..end]
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Problem {
    Watchlist,
    WatchlistCap,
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
    fn watchlists_preview_only_this_feed_and_keep_every_page_bounded_and_local() {
        use crate::model::watchlist::WatchlistInstrument;
        let source = DataSource::Schwab;
        let mut list = Watchlist::new("Personal");
        let mut add = |feed, symbol: &str| {
            list.push_unchecked(WatchlistInstrument::from_market(feed, symbol, symbol))
        };
        for i in 0..53 {
            add(source, &format!("ABC{i}"));
        }
        add(DataSource::Ibkr, "NVDA");
        add(source, "/MES");
        add(source, "ABC1");
        let preview = WatchlistPreview::new(&list, source);
        assert_eq!((preview.eligible.len(), preview.skipped), (53, 3));
        let mut prefs = Preferences {
            source,
            watchlist: Some(list.id),
            ..Default::default()
        };
        assert_eq!(
            prefs.candidates(50, Some(&preview)).unwrap_err(),
            Problem::WatchlistCap
        );
        prefs.clear_rules();
        let first = prefs.candidates(50, Some(&preview)).unwrap().unwrap();
        assert_eq!(first.len(), 50);
        assert_eq!(first[0].ticker, "ABC0");
        prefs.watchlist_page = 1;
        let last = prefs.candidates(50, Some(&preview)).unwrap().unwrap();
        assert_eq!(last.len(), 3);
        assert_eq!(last[0].ticker, "ABC50");
        assert_eq!(prefs.portable().watchlist, None);
        assert_eq!(prefs.portable().watchlist_page, 0);
        prefs.source = DataSource::Ibkr;
        assert_eq!(
            prefs.candidates(50, Some(&preview)).unwrap_err(),
            Problem::Watchlist
        );
        assert_eq!(prefs.candidates(50, None).unwrap_err(), Problem::Watchlist);
    }

    #[test]
    fn changing_providers_never_forwards_tickers_and_missing_caps_are_explicit() {
        let mut prefs = Preferences::default();
        assert!(prefs.candidates(50, None).unwrap().is_none());
        prefs.source = DataSource::Alpaca;
        prefs.lists.insert(prefs.source, "AAA BBB".into());
        assert_eq!(
            prefs.candidates(50, None).unwrap_err(),
            Problem::Capitalization
        );
        let mut filters = prefs.filters();
        filters.cap_m = 0.0;
        prefs.set_filters(filters);
        assert_eq!(prefs.candidates(50, None).unwrap().unwrap().len(), 2);
        prefs.source = DataSource::Yahoo;
        assert_eq!(prefs.candidates(50, None).unwrap_err(), Problem::Count);
        prefs.preset = Preset::OneMonth;
        assert_eq!(prefs.filters(), Preset::OneMonth.defaults());
        let restored: Preferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(prefs, restored);
    }

    #[test]
    fn screen_round_trip_preserves_sort_direction_and_distance_basis_and_reads_legacy_json() {
        let mut prefs = Preferences {
            ma_dollars: true,
            sort_column: Some(Column::Dollars),
            sort_ascending: Some(false),
            ..Preferences::default()
        };
        let initial = prefs.clone();
        prefs.heatmap = Heatmap {
            visible: true,
            size: TileSize::Volume,
            color: TileColor::ClosestMa,
            alternative_palette: true,
        };
        prefs.toggle_screen_pin(PinnedScreen::Saved("private name".into()));
        prefs.toggle_screen_pin(PinnedScreen::Preset(Preset::Liquid));
        prefs.flash_changes = true;
        assert!(prefs.same_request(&initial));
        let stored = serde_json::to_string(&prefs).unwrap();
        assert_eq!(serde_json::from_str::<Preferences>(&stored).unwrap(), prefs);
        assert!(prefs.portable().pinned_screens.is_empty());
        let captured = Screen::capture(&prefs, Section::Averages);
        let json = serde_json::to_string(&captured).unwrap();
        let restored: Screen = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, captured);
        assert!(!json.contains("private name"));
        assert_eq!(restored.sort_column, Some(Column::Dollars));
        assert_eq!(restored.sort_ascending, Some(false));
        assert!(restored.ma_dollars);

        let mut target = Preferences::default();
        restored.apply(&mut target);
        assert_eq!(target.sort_column, Some(Column::Dollars));
        assert_eq!(target.sort_ascending, Some(false));
        assert!(target.ma_dollars);
        assert_eq!(target.heatmap, prefs.heatmap);
        assert!(!target.flash_changes);
        assert!(target.pinned_screens.is_empty());

        // Existing saved screens written before sort/basis persistence still load cleanly.
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let map = value.as_object_mut().unwrap();
        map.remove("sort_column");
        map.remove("sort_ascending");
        map.remove("ma_dollars");
        map.remove("heatmap");
        let legacy: Screen = serde_json::from_value(value).unwrap();
        assert_eq!(legacy.sort_column, None);
        assert_eq!(legacy.sort_ascending, None);
        assert!(!legacy.ma_dollars);
        assert_eq!(legacy.heatmap, Heatmap::default());

        // Non-serializable dynamic Study columns are never written into a saved Screen.
        prefs.sort_column = Some(Column::Study(
            Metric::Rsi.suggested(Preset::SixMonths).field(Metric::Rsi),
        ));
        let with_study = Screen::capture(&prefs, Section::Overview);
        assert_eq!(with_study.sort_column, None);
        assert_eq!(with_study.sort_ascending, None);
        assert!(serde_json::to_string(&with_study).is_ok());
    }
}
