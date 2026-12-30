//! Synchronous, provisional matches. A provider's answer replaces its own hints, even when
//! empty. A broker suggestion comes only from its generation-checked, expiry-aware cache.

use super::{DataSource, Item, Scope, SearchResult, search};
use local_charts_market_core::market::search_text::normalize;
use local_charts_market_core::market::well_known;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const LIMIT: usize = 24;

// Search ticker entries before a base or company alias with the same spelling.
type Word = (Arc<str>, bool, usize);

#[derive(Default)]
pub(super) struct Catalog {
    pub(super) items: Arc<[Item]>,
    // Classify once. A fund after 50,000 stocks must cost the same to find as
    // a fund at the front. Offsets keep the full listing identity in one place.
    keys: HashMap<(DataSource, Scope), Vec<Word>>,
}

impl Catalog {
    pub(super) fn new(hits: impl IntoIterator<Item = SearchResult>) -> Self {
        let items: Arc<[Item]> = hits.into_iter().map(Item::Market).collect();
        let mut keys = HashMap::<(DataSource, Scope), Vec<Word>>::new();
        let mut seen = HashSet::new();
        for (i, item) in items.iter().enumerate() {
            let Some(hit) = item.market() else { continue };
            let mut terms = Vec::with_capacity(3);
            for (value, alias) in [
                (Some(hit.ticker()), false),
                (hit.base.as_deref(), true),
                (hit.company(), true),
            ] {
                let Some(text) = value else { continue };
                let word: Arc<str> = normalize(text).into();
                if !word.is_empty()
                    && seen.insert((hit.source, hit.full_symbol.as_str(), word.clone(), alias))
                {
                    terms.push((word, alias, i))
                }
            }
            if terms.is_empty() {
                continue;
            }
            for scope in Scope::TABS {
                if !scope.searches()
                    || scope == Scope::Predictions
                    || !scope.includes(hit.source)
                    || !scope.shows(hit)
                {
                    continue;
                }
                keys.entry((hit.source, scope))
                    .or_default()
                    .extend_from_slice(&terms);
            }
        }
        for rows in keys.values_mut() {
            rows.sort_unstable();
        }
        Self { items, keys }
    }

    pub(super) fn fixed() -> &'static Self {
        static CATALOG: std::sync::OnceLock<Catalog> = std::sync::OnceLock::new();
        CATALOG.get_or_init(|| {
            let crypto = well_known::COINS.iter().map(|coin| {
                let symbol = format!("{}USDT", coin.ticker);
                SearchResult::new(DataSource::Binance, symbol.clone(), symbol)
                    .pair(coin.ticker, "USDT")
            });
            // The two public US catalogues that supply the picker's popular stocks.
            let stocks = [DataSource::Yahoo, DataSource::Alpaca]
                .into_iter()
                .flat_map(|source| {
                    well_known::STOCKS
                        .iter()
                        .chain(&well_known::ETFS)
                        .map(move |stock| {
                            SearchResult::new(
                                source,
                                format!("{} — {}", stock.ticker, stock.company),
                                stock.ticker,
                            )
                            .fund(stock.etf)
                        })
                });
            Self::new(
                crypto
                    .chain(stocks)
                    .chain(search::contracts())
                    .chain(search::us_indices())
                    .chain(search::crypto_caps())
                    .chain(search::vietnam_indices())
                    .chain(search::synthetic_indices()),
            )
        })
    }

    pub(super) fn exact_ticker(
        &self,
        source: DataSource,
        scope: Scope,
        query: &str,
    ) -> Option<&SearchResult> {
        let rows = self.keys.get(&(source, scope))?;
        let needle = normalize(query);
        let first = rows.partition_point(|(key, ..)| key.as_ref() < needle.as_str());
        rows[first..]
            .iter()
            .take_while(|(key, alias, _)| !alias && key.as_ref() == needle)
            .take(LIMIT)
            .filter_map(|(_, _, i)| self.items[*i].market())
            .find(|hit| hit.ticker().eq_ignore_ascii_case(query))
    }

    fn find(&self, source: DataSource, scope: Scope, needle: &str, hits: &mut Vec<SearchResult>) {
        let Some(rows) = self.keys.get(&(source, scope)) else {
            return;
        };
        let start = rows.partition_point(|(key, ..)| key.as_ref() < needle);
        let mut added = 0;
        for (key, _, i) in &rows[start..] {
            if !key.starts_with(needle) || added >= LIMIT {
                break;
            }
            let Item::Market(hit) = &self.items[*i] else {
                continue;
            };
            if !hits.iter().any(|r| r.full_symbol == hit.full_symbol) {
                hits.push(hit.clone());
                added += 1;
            }
        }
    }
}

pub(super) struct Hints<'a> {
    pub(super) lists: &'a Catalog,
    pub(super) saved: &'a Catalog,
}

impl Hints<'_> {
    pub(super) fn find(&self, source: DataSource, scope: Scope, needle: &str) -> Vec<SearchResult> {
        if needle.is_empty() || source == DataSource::Ibkr || scope == Scope::Predictions {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for catalog in [self.lists, self.saved, Catalog::fixed()] {
            catalog.find(source, scope, needle, &mut hits);
        }
        hits
    }
}
