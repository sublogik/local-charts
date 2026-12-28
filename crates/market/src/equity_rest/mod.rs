//! Read-only equity feeds that serve bounded OHLCV ranges over HTTPS. The port
//! supplies one server-scoped bearer value. Refresh credentials never enter a venue.
mod bars;
mod quotes;
mod search;
#[cfg(test)]
mod tests;
mod wire;

use crate::catalog::us::Directory;
use crate::error::{ErrorKind, ProviderError, Statuses};
use crate::ports::clock::Clock;
use crate::ports::context::MarketContext;
use crate::ports::credentials::Credentials;
use crate::ports::http::{Http, Pace, Request, Retry};
use crate::venue::Venue;
use crate::venue::candles::Candles;
use crate::venue::info::{Caching, VenueInfo};
use crate::venue::quotes::QuoteSource;
use crate::venue::search::SymbolSearch;
use local_charts_market_core::DataSource;
use std::sync::Arc;
use std::time::Duration;

pub type Schwab = Equities<false>;
pub type Massive = Equities<true>;

pub struct Equities<const MASSIVE: bool> {
    directory: Arc<Directory>,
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

    #[cfg(test)]
    pub fn new(context: &MarketContext) -> Self {
        Self::with_directory(context, Directory::new(context))
    }

    pub(crate) fn with_directory(context: &MarketContext, directory: Arc<Directory>) -> Self {
        Self {
            directory,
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
        let result = self.http.fetch(Self::ID, &request);
        if !MASSIVE
            && matches!(
                result,
                Err(ProviderError {
                    kind: ErrorKind::Unauthorized,
                    ..
                })
            )
        {
            self.keys.invalidate_equity_token(Self::ID, &token);
        }
        result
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
        && ticker.len() <= 14
        && ticker.as_bytes()[0].is_ascii_uppercase()
        && ticker
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && !ticker.contains("..")
}

fn valid_ticker_for(massive: bool, ticker: &str) -> bool {
    if valid_ticker(ticker) {
        return true;
    }
    if massive {
        if let Some(rest) = ticker.strip_prefix("I:") {
            return (1..=14).contains(&rest.len())
                && rest.bytes().all(|b| {
                    b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
                });
        }
        if let Some(rest) = ticker.strip_prefix("C:") {
            return rest.len() == 6 && rest.bytes().all(|b| b.is_ascii_uppercase());
        }
        if let Some(rest) = ticker.strip_prefix("X:") {
            return (4..=12).contains(&rest.len())
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        }
        false
    } else {
        if let Some(rest) = ticker.strip_prefix('/') {
            return (1..=10).contains(&rest.len())
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        }
        if let Some(rest) = ticker.strip_prefix('$') {
            return (1..=12).contains(&rest.len())
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'.');
        }
        if let Some((base, quote)) = ticker.split_once('/') {
            return base.len() == 3
                && quote.len() == 3
                && base.bytes().all(|b| b.is_ascii_uppercase())
                && quote.bytes().all(|b| b.is_ascii_uppercase());
        }
        false
    }
}

fn encode_schwab_symbol(symbol: &str) -> String {
    use local_charts_market_core::market::broker_asset::{BrokerAsset, schwab_asset};
    match schwab_asset(symbol) {
        BrokerAsset::Stock => symbol.replace('.', "%2F"),
        BrokerAsset::Future | BrokerAsset::Index | BrokerAsset::Forex | BrokerAsset::Crypto => {
            symbol.replace('/', "%2F").replace('$', "%24")
        }
    }
}
