//! Kalshi prediction markets: a market's probability as a line, and a search over its series.
//! Public endpoints, no key.
//!
//! Its concerns are beside this file: `klines` (the line of a market), `search` (the series
//! list and the events that search opens), `wire` (how it writes a price) and `quotes`
//! (watchlist prices).

mod klines;
mod quotes;
mod search;
mod wire;

use self::search::Series;
use super::catalog::Catalog;
use super::ports::clock::Clock;
use super::ports::context::MarketContext;
use super::ports::http::Http;
use super::venue::Venue;
use super::venue::candles::Candles;
use super::venue::info::{Caching, VenueInfo};
use super::venue::quotes::QuoteSource;
use super::venue::search::SymbolSearch;
use local_charts_market_core::{DataSource, Listing};
use std::sync::Arc;
use std::time::Duration;

const BASE_URL: &str = "https://external-api.kalshi.com/trade-api/v2";

pub struct Kalshi {
    http: Arc<dyn Http>,
    clock: Arc<dyn Clock>,
    /// Only the searchable fields of the large, unpaginated series list.
    series: Catalog<Series>,
}

impl Kalshi {
    pub fn new(context: &MarketContext) -> Self {
        Self {
            http: context.http.clone(),
            clock: context.clock.clone(),
            series: Catalog::new(
                Listing::spot(DataSource::Kalshi),
                "catalog_kalshi_series",
                context,
            )
            .with_ttl(Duration::from_secs(12 * 3_600)),
        }
    }
}

static INFO: VenueInfo = VenueInfo {
    id: DataSource::Kalshi,
    caching: Caching::Never,
    pace: None,
};

impl Venue for Kalshi {
    fn info(&self) -> &'static VenueInfo {
        &INFO
    }

    fn candles(&self) -> Candles<'_> {
        Candles::Newest(self)
    }

    fn search(&self) -> &dyn SymbolSearch {
        self
    }

    fn quotes(&self) -> Option<&dyn QuoteSource> {
        Some(self)
    }
}
