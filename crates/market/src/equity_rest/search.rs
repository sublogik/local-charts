//! Search locally. A listing is a spelling hint, never a quote or a subscription.
//! Unknown and OTC symbols can still be typed directly, including during an outage.
use super::{Equities, valid_ticker};
use crate::catalog::search::WIDE_HITS;
use crate::error::{ErrorKind, ProviderError};
use crate::venue::search::{Found, NAME_SEPARATOR, SearchResult, StockListing, SymbolSearch};

impl<const MASSIVE: bool> Equities<MASSIVE> {
    pub fn stock_listing(&self, ticker: &str) -> Result<Option<StockListing>, ProviderError> {
        if !self.keys.equity_configured(Self::ID) {
            return Err(Self::error(ErrorKind::MissingKey));
        }
        let id = Self::ID.display_symbol(ticker.trim());
        Ok(self
            .directory
            .listings(Self::ID)
            .find(&id)
            .map(|item| item.listing()))
    }
}

impl<const MASSIVE: bool> SymbolSearch for Equities<MASSIVE> {
    fn search_tickers(&self, query: &str) -> Result<Found, ProviderError> {
        let query = query.trim();
        if query.is_empty()
            || query.len() > 128
            || query
                .chars()
                .any(|c| c.is_control() || matches!(c, '=' | '?' | '#' | '@' | ':'))
        {
            return Ok(Found::none());
        }
        if !self.keys.equity_configured(Self::ID) {
            return Err(Self::error(ErrorKind::MissingKey));
        }
        // Match class-share spellings like `BRK/B` and `BRK-B` to `BRK.B` (matching `ibkr/wire.rs`),
        // while keeping `needle` unmodified so hyphenated company names still match.
        let id = Self::ID.display_symbol(&query.replace(['-', '/'], "."));
        let directory = self.directory.listings(Self::ID);
        let needle = query.as_bytes();
        // Bound the number of allocated hits even for a single letter. Keep an
        // exact ticker ahead of prefixes and company names in either directory.
        let mut best = std::array::from_fn::<_, 4, _>(|_| [Vec::new(), Vec::new()]);
        for security in directory.iter() {
            if !valid_ticker(&security.ticker) {
                continue;
            }
            let kind = usize::from(security.fund);
            let name = security.name.as_bytes();
            let priority = if security.ticker == id {
                0
            } else if security.ticker.starts_with(&id) {
                1
            } else if name
                .get(..needle.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle))
            {
                2
            } else if best[3][kind].len() < WIDE_HITS
                && (security.ticker.contains(&id)
                    || name
                        .windows(needle.len())
                        .any(|w| w.eq_ignore_ascii_case(needle)))
            {
                3
            } else {
                continue;
            };
            if best[priority][kind].len() < WIDE_HITS {
                best[priority][kind].push(security);
            }
        }
        let direct = best[0].iter().all(Vec::is_empty) && valid_ticker(&id);
        let mut hits = Vec::new();
        let mut counts = [0; 2];
        for item in best.into_iter().flatten().flatten() {
            let count = &mut counts[usize::from(item.fund)];
            if *count == WIDE_HITS {
                continue;
            }
            if hits
                .iter()
                .any(|hit: &SearchResult| hit.full_symbol == item.ticker)
            {
                continue;
            }
            hits.push(
                SearchResult::new(
                    Self::ID,
                    format!("{}{NAME_SEPARATOR}{}", item.ticker, item.name),
                    item.ticker.clone(),
                )
                .fund(item.fund),
            );
            *count += 1;
        }
        if direct {
            hits.push(SearchResult::new(Self::ID, &id, &id));
        }
        Ok(Found::answered(hits))
    }
}
