//! Shares and funds reported by TWS, preserving the identity of each exchange listing.

use super::Ibkr;
use super::wire::{self, provider_error};
use crate::catalog::search::WIDE_HITS;
use crate::error::ProviderError;
use crate::ports::gateway::Share;
use crate::venue::search::{Cut, Found, NAME_SEPARATOR, SearchResult, SymbolSearch};
use local_charts_market_core::DataSource;
use local_charts_market_core::market::asset_name::company_name;
use local_charts_market_core::market::{
    ibkr_listing::{Kind, Listing},
    option,
};

/// Existing US SMART watchlists and archives keep their original ids. All other listings
/// (international stocks and all non-stock asset classes) use the broker's own contract identity,
/// never a guess based on the spelling of a ticker.
fn hit(share: &Share) -> Option<SearchResult> {
    let ticker = wire::id(&share.ticker);
    let name = company_name(&share.name);
    let primary = share.exchange.to_uppercase();
    let (id, label) = if share.kind == Kind::Stock {
        let domestic = share.currency.eq_ignore_ascii_case("USD")
            && matches!(
                primary.as_str(),
                "NASDAQ" | "NYSE" | "AMEX" | "ARCA" | "NYSEARCA" | "BATS" | "IEX" | "ISLAND"
            );
        if domestic {
            (ticker.clone(), format!("{ticker}{NAME_SEPARATOR}{name}"))
        } else {
            let id = Listing::id(&ticker, &primary, &share.currency, share.con_id)?;
            (
                id,
                format!(
                    "{ticker}{NAME_SEPARATOR}{name} · {primary} · {}",
                    share.currency
                ),
            )
        }
    } else {
        let id = Listing::id_for(share.kind, &ticker, &primary, &share.currency, share.con_id)?;
        (
            id,
            format!(
                "{ticker}{NAME_SEPARATOR}{name} · {} · {primary} · {}",
                share.kind.label(),
                share.currency
            ),
        )
    };
    let label = if share.future.is_some() {
        format!("{ticker}{NAME_SEPARATOR}{name}")
    } else {
        label
    };
    let mut hit = SearchResult::new(DataSource::Ibkr, label, id).fund(share.fund);
    hit.future = share.future.clone().map(Box::new);
    Some(hit)
}

impl SymbolSearch for Ibkr {
    fn search_tickers(&self, query: &str) -> Result<Found, ProviderError> {
        let pattern = wire::typed(query);
        if pattern.is_empty() {
            return Ok(Found::none());
        }
        // A whole contract symbol names its market itself; the program's symbol search knows no
        // options. Offered only with the program there to chart it.
        if let Some(contract) = option::parse(&pattern) {
            self.gateway.check().map_err(provider_error)?;
            let id = pattern.to_uppercase();
            let hit = SearchResult::new(
                DataSource::Ibkr,
                format!("{id}{NAME_SEPARATOR}{}", contract.name()),
                id.clone(),
            );
            return Ok(Found::ranked(vec![hit], id, Cut::First(WIDE_HITS)));
        }
        // The program knows a class share by its space (`BRK B`) and finds nothing for the dot.
        let shares = self
            .gateway
            .search(&wire::ticker(&pattern))
            .map_err(provider_error)?;
        Ok(results(&pattern, &shares))
    }

    fn cached_tickers(&self, query: &str) -> Option<(Found, bool)> {
        let pattern = wire::typed(query);
        if pattern.is_empty() || option::parse(&pattern).is_some() {
            return None;
        }
        let (shares, complete) = self.gateway.cached_search(&wire::ticker(&pattern))?;
        Some((results(&pattern, &shares), complete))
    }
}

fn results(pattern: &str, shares: &[Share]) -> Found {
    let hits: Vec<_> = shares.iter().filter_map(hit).collect();
    if hits.iter().any(|hit| hit.future.is_some()) {
        Found::answered(hits)
    } else {
        Found::ranked(hits, pattern.to_uppercase(), Cut::First(WIDE_HITS))
    }
}
