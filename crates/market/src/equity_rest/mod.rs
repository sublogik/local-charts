//! Read-only equity feeds that serve bounded OHLCV ranges over HTTPS. The port
//! supplies one server-scoped bearer value. Refresh credentials never enter a venue.
mod bars;
mod quotes;
#[cfg(test)]
mod tests;
mod wire;

use crate::error::{ErrorKind, ProviderError, Statuses};
use crate::ports::clock::Clock;
use crate::ports::context::MarketContext;
use crate::ports::credentials::Credentials;
use crate::ports::http::{Http, Pace, Request, Retry};
use crate::venue::Venue;
use crate::venue::candles::Candles;
use crate::venue::info::{Caching, VenueInfo};
use crate::venue::quotes::QuoteSource;
use crate::venue::search::{Found, SearchResult, SymbolSearch};
use degenview_market_core::DataSource;
use std::sync::Arc;
use std::time::Duration;

pub type Schwab = Equities<false>;
pub type Massive = Equities<true>;

pub struct Equities<const MASSIVE: bool> {
    clock: Arc<dyn Clock>,
    keys: Arc<dyn Credentials>,
    http: Arc<dyn Http>,
}

static SCHWAB_INFO: VenueInfo = VenueInfo {
    id: DataSource::Schwab,
    caching: Caching::Always(Duration::from_secs(10)),
    pace: Some(Pace::Schwab),
};

static MASSIVE_INFO: VenueInfo = VenueInfo {
    id: DataSource::Massive,
    caching: Caching::Always(Duration::from_secs(60)),
    pace: Some(Pace::Massive),
};

impl<const MASSIVE: bool> Equities<MASSIVE> {
    const ID: DataSource = if MASSIVE {
        DataSource::Massive
    } else {
        DataSource::Schwab
    };

    pub fn new(context: &MarketContext) -> Self {
        Self {
            clock: context.clock.clone(),
            keys: context.credentials.clone(),
            http: context.http.clone(),
        }
    }

    fn error(kind: ErrorKind) -> ProviderError {
        ProviderError::new(Self::ID, kind)
    }

    fn get(&self, url: &str) -> Result<String, ProviderError> {
        // Keep the credential bound to its own provider even if a future caller
        // starts accepting a next-page URL from a response.
        let prefix = if MASSIVE {
            "https://api.massive.com/"
        } else {
            "https://api.schwabapi.com/marketdata/"
        };
        if !url.starts_with(prefix) {
            return Err(Self::error(ErrorKind::Unauthorized));
        }
        const STATUSES: Statuses = &[
            (401, ErrorKind::Unauthorized),
            (403, ErrorKind::NotInPlan),
            (404, ErrorKind::UnknownSymbol),
        ];
        let token = self.keys.equity_token(Self::ID)?;
        if token.is_empty() || !token.bytes().all(|v| v.is_ascii_graphic()) {
            return Err(Self::error(ErrorKind::Unauthorized));
        }
        let authorization = format!("Bearer {token}");
        let headers = [
            ("Authorization", authorization.as_str()),
            ("Accept", "application/json"),
        ];
        let mut request = Request::get(url)
            .headers(&headers)
            .statuses(STATUSES)
            .retry(Retry::Never);
        if let Some(pace) = self.info().pace {
            request = request.paced(pace);
        }
        self.http.fetch(Self::ID, &request)
    }
}

impl<const MASSIVE: bool> Venue for Equities<MASSIVE> {
    fn info(&self) -> &'static VenueInfo {
        if MASSIVE { &MASSIVE_INFO } else { &SCHWAB_INFO }
    }
    fn candles(&self) -> Candles<'_> {
        Candles::Ranged(self)
    }
    fn search(&self) -> &dyn SymbolSearch {
        self
    }
    fn quotes(&self) -> Option<&dyn QuoteSource> {
        Some(self)
    }
}

fn valid_ticker(ticker: &str) -> bool {
    !ticker.is_empty()
        && ticker.len() <= 12
        && ticker.as_bytes()[0].is_ascii_uppercase()
        && ticker
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && !ticker.contains("..")
}

impl<const MASSIVE: bool> SymbolSearch for Equities<MASSIVE> {
    fn search_tickers(&self, query: &str) -> Result<Found, ProviderError> {
        // Exact symbol entry does not spend a market-data request on each keystroke.
        let id = Self::ID.display_symbol(query.trim());
        if !valid_ticker(&id) {
            return Ok(Found::none());
        }
        if !self.keys.equity_configured(Self::ID) {
            return Err(Self::error(ErrorKind::MissingKey));
        }
        Ok(Found::answered(vec![SearchResult::new(
            Self::ID,
            id.clone(),
            id,
        )]))
    }
}
