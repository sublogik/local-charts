//! The Watchlists tab: the markets of the user's watchlists, in their order, grouped by list.
//! Nothing is searched; the query filters what the lists already hold.

use super::search::opens_as_market;
use super::{Item, Lookup, PickMode, Rows, local::Catalog};
use crate::model::watchlist::{Watchlist, WatchlistInstrument};
use crate::service::work_queue::{self, Pending};
use crate::store::watchlist::WatchlistStore;
use eframe::egui::Context;
use local_charts_market::venue::search::{NAME_SEPARATOR, SearchResult};
use local_charts_market_core::DataSource;
use local_charts_market_core::market::search_text::normalize;
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};
use std::{collections::HashMap, sync::Arc};

/// One watchlist and the markets of it the picker can open.
#[derive(Clone, Debug, PartialEq)]
pub struct WatchlistGroup {
    pub name: String,
    pub markets: Vec<SearchResult>,
}

/// The groups for `lists`, leaving out lists with nothing the picker can open (empty ones, and
/// ones holding only prediction markets, indices or portfolio cards).
pub fn groups(lists: &[Watchlist]) -> Vec<WatchlistGroup> {
    lists
        .iter()
        .filter_map(|list| {
            let markets: Vec<SearchResult> = list.instruments().filter_map(market).collect();
            (!markets.is_empty()).then(|| WatchlistGroup {
                name: list.name.clone(),
                markets,
            })
        })
        .collect()
}

/// A row of a watchlist as a search hit, named as its exchange names it. `None` for what the
/// picker does not open: a portfolio card, a prediction market, a CoinMarketCap index.
fn market(item: &WatchlistInstrument) -> Option<SearchResult> {
    let source = item.instrument.source;
    if item.card.is_some() || !opens_as_market(source) {
        return None;
    }
    let id = item.instrument.symbol.as_str();
    Some(match source {
        DataSource::Alpaca | DataSource::Yahoo | DataSource::Ibkr => {
            let ticker = source.display_symbol(id);
            let name = item.shown_name();
            let symbol = if name.is_empty() || name.eq_ignore_ascii_case(&ticker) {
                ticker.clone()
            } else {
                format!("{ticker}{NAME_SEPARATOR}{name}")
            };
            SearchResult::new(source, symbol, id)
        }
        // Named as the search names them, by ticker and title.
        DataSource::CryptoCap => {
            let symbol = source.crypto_cap(id).map_or_else(
                || source.display_symbol(id),
                |cap| format!("{}{NAME_SEPARATOR}{}", cap.symbol, cap.name),
            );
            SearchResult::new(source, symbol, id)
        }
        _ if source.is_opaque(id) => {
            let title = item.display_name.as_deref().unwrap_or(&item.name);
            let result = SearchResult::new(source, title, id);
            match title.split_once('/') {
                Some((base, quote)) => result.pair(base, quote),
                None => result,
            }
        }
        DataSource::CoinGecko => {
            let ticker = if item.label.is_empty() {
                id.to_uppercase()
            } else {
                item.label.to_uppercase()
            };
            SearchResult::new(source, ticker, id)
        }
        _ => {
            // Binance and Coinbase: the name is the id; the pair is read from it.
            let result = SearchResult::new(source, source.display_symbol(id), id);
            match source.quote_asset(id) {
                Some(quote) => result.pair(source.base_asset(id), quote),
                None => result,
            }
        }
    })
}

/// Keep watchlist order (including repeated markets on different lists). The Watchlists tab
/// searches substrings, unlike the ranked prefix matches on All.
#[derive(Default)]
pub(super) struct Directory {
    index: Arc<Index>,
    loading: bool,
    last: Option<(Lookup, PickMode, Matches)>,
}

#[derive(Default)]
struct Index {
    catalog: Catalog,
    resolved: Vec<Company>,
    heads: Vec<(usize, String)>,
    text: Vec<String>,
    // Every character begins one possible substring. A prefix lookup on
    // these suffixes finds the matching set without scanning each company.
    suffixes: Vec<(usize, usize)>,
    sources: HashMap<DataSource, Vec<u64>>,
    all: Arc<[usize]>,
}

/// A company learned from the stock listings is an in-memory enrichment.
/// It deliberately does not bump the watchlist's edit time.
struct Company {
    list: usize,
    entry: usize,
    name: Option<String>,
}

impl Company {
    fn matches(&self, lists: &[Watchlist]) -> bool {
        lists
            .get(self.list)
            .and_then(|l| l.entries.get(self.entry))
            .and_then(|e| e.instrument())
            .is_some_and(|i| i.resolved_name == self.name)
    }
}

/// Pickers over the same store share one immutable index. A private filter and
/// keyboard cursor on one tab cannot change what another tab has selected.
#[derive(Default)]
struct Cache {
    owner: Weak<Mutex<WatchlistStore>>,
    versions: Vec<Version>,
    index: Arc<Index>,
    building: Option<Pending<(Vec<Version>, Arc<Index>)>>,
    next_company: usize,
    last_warm: Option<Instant>,
}

const SMALL: usize = 128;
type Shared = Arc<Mutex<WatchlistStore>>;

fn cache(ctx: &Context, shared: &Shared) -> Arc<Mutex<Cache>> {
    let id = eframe::egui::Id::unique("symbol_search_directory").with(Arc::as_ptr(shared));
    ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with(id, || {
            Arc::new(Mutex::new(Cache {
                owner: Arc::downgrade(shared),
                ..Cache::default()
            }))
        })
        .clone()
    })
}

/// A large saved list should be ready by the first edit. This never fetches
/// market data, requests a refresh or waits for the store on the frame thread.
pub(crate) fn warm(ctx: &Context, shared: &Shared) {
    if let Ok(mut entry) = cache(ctx, shared).try_lock() {
        if entry
            .last_warm
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        entry.last_warm = Some(Instant::now());
        entry.refresh(ctx, shared, false);
    }
}

impl Cache {
    fn refresh(&mut self, ctx: &Context, shared: &Shared, active: bool) {
        let Ok(store) = shared.try_lock() else {
            if active {
                ctx.request_repaint_after(Duration::from_millis(30));
            }
            return;
        };
        let lists = store.lists();
        let small = lists.iter().map(|l| l.entries.len()).sum::<usize>() <= SMALL;
        if small && !active && self.versions.is_empty() {
            return;
        }
        if self.versions.len() == lists.len()
            && self
                .versions
                .iter()
                .zip(lists)
                .all(|(old, now)| old.matches(now))
        {
            if let Some(ready) = self
                .building
                .as_mut()
                .and_then(|job| job.poll_or(Default::default))
            {
                self.building = None;
                if ready.0 == self.versions {
                    self.index = ready.1;
                } else {
                    self.versions.clear();
                    ctx.request_repaint();
                    return;
                }
            }
            // Check a bounded slice each frame. Resolution never edits identities.
            let companies = &self.index.resolved;
            let end = (self.next_company + SMALL).min(companies.len());
            let unchanged = companies[self.next_company..end]
                .iter()
                .all(|c| c.matches(lists));
            self.next_company = if end == companies.len() { 0 } else { end };
            if unchanged {
                return;
            }
        }
        self.versions = lists.iter().map(Version::of).collect();
        self.next_company = 0;
        self.building = None;
        if small {
            let lists = lists.to_vec();
            drop(store);
            self.index = Arc::new(Index::from_lists(&lists));
        } else {
            drop(store);
            let owner = self.owner.clone();
            let wanted = self.versions.clone();
            self.index = Default::default();
            self.building = Some(work_queue::start(Some(ctx.into()), move || {
                let Some(shared) = owner.upgrade() else {
                    return Default::default();
                };
                let Ok(store) = shared.lock() else {
                    return Default::default();
                };
                let lists = store.lists();
                if lists.len() != wanted.len()
                    || !wanted.iter().zip(lists).all(|(v, l)| v.matches(l))
                {
                    return Default::default();
                }
                let lists = lists.to_vec();
                drop(store);
                (wanted, Arc::new(Index::from_lists(&lists)))
            }));
        }
    }
}

/// WatchlistStore replaces a list's entries on an edit, including two
/// edits in one millisecond. The allocation is a change signal, never an
/// instrument identity and never dereferenced after the lock is released.
#[derive(Clone, PartialEq)]
struct Version {
    id: u64,
    edited: i64,
    count: usize,
    allocation: usize,
    name: String,
}

impl Version {
    fn of(list: &Watchlist) -> Self {
        Self {
            id: list.id,
            edited: list.updated_at_ms,
            count: list.entries.len(),
            allocation: list.entries.as_ptr().addr(),
            name: list.name.clone(),
        }
    }
    fn matches(&self, list: &Watchlist) -> bool {
        self.id == list.id
            && self.edited == list.updated_at_ms
            && self.count == list.entries.len()
            && self.allocation == list.entries.as_ptr().addr()
            && self.name == list.name
    }
}

#[derive(Clone, Default)]
pub(super) struct Matches {
    pub(super) entries: Arc<[Item]>,
    pub(super) offsets: Arc<[usize]>,
    heads: Vec<(usize, String)>,
}

impl Directory {
    pub(super) fn catalog(&self) -> &Catalog {
        &self.index.catalog
    }
    pub(super) fn is_empty(&self) -> bool {
        self.index.catalog.items.is_empty()
    }
    pub(super) fn loading(&self) -> bool {
        self.loading
    }

    pub(super) fn update(&mut self, ctx: &Context, shared: &Shared) -> bool {
        let shared_cache = cache(ctx, shared);
        let Ok(mut current) = shared_cache.try_lock() else {
            ctx.request_repaint_after(Duration::from_millis(30));
            return false;
        };
        current.refresh(ctx, shared, true);
        if Arc::ptr_eq(&self.index, &current.index) && self.loading == current.building.is_some() {
            return false;
        }
        self.index = Arc::clone(&current.index);
        self.loading = current.building.is_some();
        self.last = None;
        true
    }

    #[cfg(test)]
    pub(super) fn new(groups: Vec<WatchlistGroup>) -> Self {
        Self {
            index: Arc::new(Index::new(groups)),
            ..Self::default()
        }
    }
}

impl Index {
    fn from_lists(lists: &[Watchlist]) -> Self {
        let mut index = Self::new(groups(lists));
        for (list, source) in lists.iter().enumerate() {
            for (entry, row) in source.entries.iter().enumerate() {
                if let Some(item) = row.instrument()
                    && item.is_named_by_ticker()
                {
                    index.resolved.push(Company {
                        list,
                        entry,
                        name: item.resolved_name.clone(),
                    });
                }
            }
        }
        index
    }
    fn new(groups: Vec<WatchlistGroup>) -> Self {
        let mut heads = Vec::new();
        let mut text = Vec::new();
        let mut markets = Vec::new();
        for group in groups {
            if !group.markets.is_empty() {
                heads.push((markets.len(), group.name));
            }
            for hit in group.markets {
                let mut fields = normalize(hit.ticker());
                let base = normalize(&hit.base_asset());
                if !fields.contains(&base) {
                    fields.push('\0');
                    fields.push_str(&base);
                }
                if let Some(company) = hit.company() {
                    fields.push('\0');
                    fields.push_str(&normalize(company));
                }
                text.push(fields);
                markets.push(hit);
            }
        }
        let mut suffixes = Vec::new();
        let mut sources = HashMap::new();
        for (row, fields) in text.iter().enumerate() {
            let source = sources
                .entry(markets[row].source)
                .or_insert_with(|| vec![0_u64; text.len().div_ceil(64)]);
            source[row / 64] |= 1 << (row % 64);
            suffixes.extend(
                fields
                    .char_indices()
                    .filter(|&(_, ch)| ch != '\0')
                    .map(|(at, _)| (row, at)),
            );
        }
        suffixes.sort_unstable_by_key(|&(row, at)| &text[row][at..]);
        Self {
            catalog: Catalog::new(markets),
            heads,
            sources,
            all: (0..text.len()).collect(),
            suffixes,
            text,
            ..Self::default()
        }
    }

    fn offsets(&self, lookup: &Lookup, mode: PickMode) -> Arc<[usize]> {
        let needle = normalize(&lookup.query);
        let unrestricted = self.sources.keys().all(|&s| lookup.allows(s));
        if unrestricted && needle.is_empty() && mode != PickMode::Watchlist {
            return self.all.clone();
        }
        let n = self.text.len();
        let mut words = vec![0_u64; n.div_ceil(64)];
        if needle.is_empty() {
            words.fill(u64::MAX);
            if !n.is_multiple_of(64)
                && let Some(last) = words.last_mut()
            {
                *last = (1 << (n % 64)) - 1;
            }
        } else {
            let first = self
                .suffixes
                .partition_point(|&(row, at)| &self.text[row][at..] < needle.as_str());
            let rest = &self.suffixes[first..];
            let count =
                rest.partition_point(|&(row, at)| self.text[row][at..].starts_with(&needle));
            if count == 0 {
                return Arc::default();
            }
            for &(row, _) in &rest[..count] {
                words[row / 64] |= 1 << (row % 64);
            }
        }
        for (&source, hidden) in &self.sources {
            if !lookup.allows(source) {
                for (word, mask) in words.iter_mut().zip(hidden) {
                    *word &= !mask;
                }
            }
        }
        // A bit can be set by several matches in a single row. Read it once
        // in watchlist order, including a second occurrence in another list.
        let count = words.iter().map(|word| word.count_ones() as usize).sum();
        if count == n && mode != PickMode::Watchlist {
            return self.all.clone();
        }
        let mut offsets = Vec::with_capacity(count);
        for (index, mut word) in words.into_iter().enumerate() {
            while word != 0 {
                let row = index * 64 + word.trailing_zeros() as usize;
                if mode != PickMode::Watchlist
                    || self.catalog.items[row]
                        .market()
                        .is_some_and(|hit| mode.accepts(hit))
                {
                    offsets.push(row);
                }
                word &= word - 1;
            }
        }
        offsets.into()
    }
}

impl Directory {
    pub(super) fn rows(&mut self, lookup: &Lookup, mode: PickMode) -> Rows {
        if let Some((prev, who, hits)) = &self.last
            && prev == lookup
            && *who == mode
        {
            return Rows::filtered(hits.clone());
        }
        let offsets = self.index.offsets(lookup, mode);
        let mut heads = Vec::new();
        for (group, (first, title)) in self.index.heads.iter().enumerate() {
            let at = offsets.partition_point(|i| i < first);
            let end = self
                .index
                .heads
                .get(group + 1)
                .map_or(self.index.text.len(), |(i, _)| *i);
            if offsets.get(at).is_some_and(|i| *i < end) {
                heads.push((at, title.clone()));
            }
        }
        let hits = Matches {
            entries: self.index.catalog.items.clone(),
            offsets,
            heads,
        };
        self.last = Some((lookup.clone(), mode, hits.clone()));
        Rows::filtered(hits)
    }
}

impl Rows {
    fn filtered(hits: Matches) -> Self {
        Self {
            heads: hits.heads.clone(),
            matches: Some(hits),
            ..Self::default()
        }
    }
}

#[cfg(test)]
/// Whether `result` answers `query` (letters and digits only; empty matches all): its ticker, its
/// asset or its company contains it.
pub fn matches(result: &SearchResult, query: &str) -> bool {
    let needle = normalize(query);
    needle.is_empty()
        || normalize(result.ticker()).contains(&needle)
        || normalize(&result.base_asset()).contains(&needle)
        || result
            .company()
            .is_some_and(|company| normalize(company).contains(&needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::InstrumentId;

    fn item(source: DataSource, id: &str, name: &str) -> WatchlistInstrument {
        WatchlistInstrument::new(InstrumentId::new(source, id), name, "")
    }

    #[test]
    fn watchlist_rows_read_as_the_exchange_names_them() {
        let btc = market(&item(DataSource::Binance, "BTCUSDT", "BTC/USDT")).unwrap();
        assert_eq!(btc.symbol, "BTCUSDT");
        assert_eq!(
            (btc.base.as_deref(), btc.quote.as_deref()),
            (Some("BTC"), Some("USDT"))
        );
        let eth = market(&item(DataSource::Coinbase, "eth-usd", "ETH/USD")).unwrap();
        assert_eq!(eth.symbol, "ETH-USD");
        assert_eq!(
            (eth.base.as_deref(), eth.quote.as_deref()),
            (Some("ETH"), Some("USD"))
        );
        let perp = market(&item(DataSource::Binance, "BTCUSDT.P", "BTC")).unwrap();
        assert_eq!(perp.symbol, "BTCUSDT.P");
        assert_eq!(
            (perp.base.as_deref(), perp.quote.as_deref()),
            (Some("BTC"), Some("USDT"))
        );
        let apple = market(&item(DataSource::Alpaca, "AAPL", "Apple Inc.")).unwrap();
        assert_eq!(apple.symbol, "AAPL — Apple Inc.");
        assert_eq!(apple.full_symbol, "AAPL");
        let dex = market(&item(DataSource::DexScreener, "0xpair", "PEPE/WETH")).unwrap();
        assert_eq!(dex.symbol, "PEPE/WETH");
        assert_eq!(dex.quote.as_deref(), Some("WETH"));
    }

    #[test]
    fn what_the_picker_cannot_open_is_left_out() {
        assert!(market(&item(DataSource::Polymarket, "token", "Will it?")).is_none());
        assert!(market(&item(DataSource::CoinMarketCap, "fear-greed", "Fear")).is_none());
    }

    #[test]
    fn lists_with_nothing_to_open_are_dropped_and_order_is_kept() {
        let mut crypto = Watchlist::new("Crypto");
        crypto
            .add(item(DataSource::Binance, "ETHUSDT", "ETH"), None)
            .unwrap();
        crypto
            .add(item(DataSource::Binance, "BTCUSDT", "BTC"), None)
            .unwrap();
        let mut bets = Watchlist::new("Bets");
        bets.add(item(DataSource::Polymarket, "token", "Q?"), None)
            .unwrap();
        let groups = groups(&[crypto, bets, Watchlist::new("Empty")]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name, "Crypto");
        let names: Vec<&str> = groups[0]
            .markets
            .iter()
            .map(|m| m.symbol.as_str())
            .collect();
        assert_eq!(names, ["ETHUSDT", "BTCUSDT"]);
    }

    #[test]
    fn indexed_substrings_preserve_market_order_sections_and_unicode() {
        use super::super::Scope;
        let hit = |ticker: &str| SearchResult::new(DataSource::Yahoo, ticker, ticker);
        let groups = vec![
            WatchlistGroup {
                name: "One".into(),
                markets: vec![hit("AA — Sữa Việt"), hit("AAA — André"), hit("MS — Москва")],
            },
            WatchlistGroup {
                name: "Two".into(),
                markets: vec![hit("AA — Sữa Việt"), hit("CC — 東京")],
            },
        ];
        let mut lists = Directory::new(groups.clone());
        for query in [
            "",
            "A",
            "AA",
            "AAa",
            "aS",
            "SUA",
            "Viet",
            "ré",
            "о",
            "ск",
            "Москва",
            "東",
            "東京",
            "X",
        ] {
            let lookup = Lookup::of(query, Scope::Watchlists, None);
            let indexed = lists.rows(&lookup, PickMode::Chart);
            let mut expected = Vec::new();
            let mut headings = Vec::new();
            for group in &groups {
                let start = expected.len();
                expected.extend(group.markets.iter().filter(|hit| matches(hit, query)));
                if expected.len() > start {
                    headings.push((start, group.name.clone()));
                }
            }
            assert_eq!(
                indexed.iter().filter_map(Item::market).collect::<Vec<_>>(),
                expected,
                "{query}"
            );
            assert_eq!(indexed.heads, headings, "{query}");
        }
    }

    #[test]
    fn hidden_and_explicit_sources_filter_even_the_last_partial_word() {
        use super::super::Scope;
        let markets = (0..=128)
            .map(|i| {
                let source = if i % 2 == 0 {
                    DataSource::Yahoo
                } else {
                    DataSource::Alpaca
                };
                let ticker = format!("T{i}");
                SearchResult::new(source, format!("{ticker} — Sữa Việt Việt"), ticker)
            })
            .collect::<Vec<_>>();
        let mut lists = Directory::new(vec![WatchlistGroup {
            name: "Mixed".into(),
            markets: markets.clone(),
        }]);
        for query in ["", "viet", "T1", "T64", "T128", "Absent"] {
            for venue in [None, Some(DataSource::Alpaca), Some(DataSource::Yahoo)] {
                let mut lookup = Lookup::of(query, Scope::Watchlists, venue);
                lookup.visible = Some(Arc::from([DataSource::Alpaca]));
                let expected = markets
                    .iter()
                    .filter(|hit| {
                        hit.source == venue.unwrap_or(DataSource::Alpaca) && matches(hit, query)
                    })
                    .collect::<Vec<_>>();
                for mode in [PickMode::Chart, PickMode::Watchlist] {
                    assert_eq!(
                        lists
                            .rows(&lookup, mode)
                            .iter()
                            .filter_map(Item::market)
                            .collect::<Vec<_>>(),
                        expected
                    );
                }
            }
        }
    }

    #[test]
    fn replacing_a_large_list_also_drops_its_in_flight_directory() {
        use super::super::Scope;
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let mut store = WatchlistStore::new(db);
        let mut old = Watchlist::new("Old");
        for i in 0..150 {
            old.add(item(DataSource::Yahoo, &format!("OLD{i}"), "Former"), None)
                .unwrap();
        }
        let id = store.add_lists(vec![old]).pop().unwrap().unwrap();
        let shared = Arc::new(Mutex::new(store));
        let mut lists = Directory::default();
        let ctx = Context::default();
        assert!(lists.update(&ctx, &shared));
        assert!(lists.loading());
        {
            let mut store = shared.lock().unwrap();
            assert!(store.delete_list(id).unwrap());
            store
                .create_list("New", Some(item(DataSource::Yahoo, "NEW1", "Current")))
                .unwrap();
        }
        work_queue::wait_until("read the replacement directory", || {
            lists.update(&ctx, &shared)
        });
        assert!(!lists.loading());
        let lookup = |q| Lookup::of(q, Scope::Watchlists, None);
        assert_eq!(lists.rows(&lookup("OLD149"), PickMode::Chart).len(), 0);
        assert_eq!(lists.rows(&lookup("NEW1"), PickMode::Chart).len(), 1);
        assert!(!lists.update(&ctx, &shared));
    }

    #[test]
    fn an_idle_build_serves_two_tabs_and_another_store_never_inherits_it() {
        use super::super::Scope;
        let make = || {
            Arc::new(Mutex::new(WatchlistStore::new(Arc::new(Mutex::new(
                crate::store::Store::open_in_memory().unwrap(),
            )))))
        };
        let shared = make();
        let mut list = Watchlist::new("Saved");
        for i in 0..150 {
            list.add(item(DataSource::Yahoo, &format!("ZZQ{i}"), "North"), None)
                .unwrap();
        }
        shared
            .lock()
            .unwrap()
            .add_lists(vec![list])
            .pop()
            .unwrap()
            .unwrap();
        let ctx = Context::default();
        warm(&ctx, &shared);
        let cached = cache(&ctx, &shared);
        assert!(cached.lock().unwrap().building.is_some());
        let mut first = Directory::default();
        let mut second = Directory::default();
        work_queue::wait_until("the background listing index", || {
            first.update(&ctx, &shared);
            !first.loading() && !first.is_empty()
        });
        second.update(&ctx, &shared);
        assert!(Arc::ptr_eq(&first.index, &second.index));
        let query = Lookup::of("ZZQ137", Scope::Watchlists, None);
        assert_eq!(first.rows(&query, PickMode::Chart).len(), 1);
        second.update(&ctx, &make());
        assert_eq!(second.rows(&query, PickMode::Chart).len(), 0);
        assert_eq!(first.rows(&query, PickMode::Chart).len(), 1);
    }

    #[test]
    fn a_resolved_company_becomes_searchable_without_a_persisted_edit() {
        use super::super::Scope;
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let mut store = WatchlistStore::new(db);
        store
            .create_list("Other", Some(item(DataSource::Yahoo, "ZZQ", "ZZQ")))
            .unwrap();
        let shared = Arc::new(Mutex::new(store));
        let mut lists = Directory::default();
        let ctx = Context::default();
        lists.update(&ctx, &shared);
        let query = Lookup::of("Learned", Scope::Watchlists, None);
        assert!(lists.rows(&query, PickMode::Chart).is_empty());
        shared
            .lock()
            .unwrap()
            .resolve_companies(&|id| (id.symbol == "ZZQ").then(|| "Learned Company".to_owned()));
        assert!(lists.update(&ctx, &shared));
        let hits = lists.rows(&query, PickMode::Chart);
        assert_eq!(
            hits.get(0).and_then(Item::market).unwrap().full_symbol,
            "ZZQ"
        );
        assert!(!lists.update(&ctx, &shared));
    }

    #[test]
    fn the_query_filters_by_ticker_asset_or_company() {
        let apple = SearchResult::new(DataSource::Alpaca, "AAPL — Apple Inc.", "AAPL");
        let btc = SearchResult::new(DataSource::Binance, "BTCUSDT", "BTCUSDT").pair("BTC", "USDT");
        assert!(matches(&apple, ""));
        assert!(matches(&apple, "apple"));
        assert!(matches(&apple, "aap"));
        assert!(!matches(&apple, "btc"));
        assert!(matches(&btc, "btc-usdt"));
        assert!(matches(&btc, "BTC"));
        assert!(!matches(&btc, "eth"));
    }
}
