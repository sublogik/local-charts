//! Search locally across US stocks and curated chartable futures, indices, forex, and crypto
//! instruments supported by each broker. Unknown and OTC symbols can still be typed directly,
//! including during an outage.
use super::{Equities, valid_ticker, valid_ticker_for};
use crate::catalog::search::WIDE_HITS;
use crate::error::{ErrorKind, ProviderError};
use crate::venue::search::{Found, NAME_SEPARATOR, SearchResult, StockListing, SymbolSearch};

const SCHWAB_INSTRUMENTS: &[(&str, &str)] = &[
    // Futures (CME / CBOT / NYMEX / COMEX / CFE)
    ("/ES", "E-mini S&P 500 Futures"),
    ("/MES", "Micro E-mini S&P 500 Futures"),
    ("/NQ", "E-mini Nasdaq-100 Futures"),
    ("/MNQ", "Micro E-mini Nasdaq-100 Futures"),
    ("/YM", "E-mini Dow Futures"),
    ("/MYM", "Micro E-mini Dow Futures"),
    ("/RTY", "E-mini Russell 2000 Futures"),
    ("/M2K", "Micro E-mini Russell 2000 Futures"),
    ("/GC", "Gold Futures"),
    ("/MGC", "Micro Gold Futures"),
    ("/SI", "Silver Futures"),
    ("/SIL", "Micro Silver Futures"),
    ("/HG", "Copper Futures"),
    ("/CL", "Crude Oil Futures"),
    ("/MCL", "Micro WTI Crude Oil Futures"),
    ("/NG", "Natural Gas Futures"),
    ("/RB", "RBOB Gasoline Futures"),
    ("/HO", "Heating Oil Futures"),
    ("/ZB", "30-Year US Treasury Bond Futures"),
    ("/ZN", "10-Year US Treasury Note Futures"),
    ("/ZF", "5-Year US Treasury Note Futures"),
    ("/ZT", "2-Year US Treasury Note Futures"),
    ("/ZC", "Corn Futures"),
    ("/ZW", "Wheat Futures"),
    ("/ZS", "Soybean Futures"),
    ("/6E", "Euro FX Futures"),
    ("/6J", "Japanese Yen Futures"),
    ("/6B", "British Pound Futures"),
    ("/6C", "Canadian Dollar Futures"),
    ("/6A", "Australian Dollar Futures"),
    ("/MBT", "Micro Bitcoin Futures"),
    ("/MET", "Micro Ether Futures"),
    ("/VX", "Cboe VIX Futures"),
    // Indices
    ("$SPX", "S&P 500 Index"),
    ("$NDX", "Nasdaq 100 Index"),
    ("$DJI", "Dow Jones Industrial Average"),
    ("$RUT", "Russell 2000 Index"),
    ("$VIX", "Cboe Volatility Index"),
    ("$COMPX", "Nasdaq Composite Index"),
    ("$TNX", "10-Year Treasury Yield Index"),
    ("$NYA", "NYSE Composite Index"),
    ("$OEX", "S&P 100 Index"),
    ("$MID", "S&P MidCap 400 Index"),
    // Forex
    ("EUR/USD", "Euro / US Dollar"),
    ("GBP/USD", "British Pound / US Dollar"),
    ("USD/JPY", "US Dollar / Japanese Yen"),
    ("USD/CAD", "US Dollar / Canadian Dollar"),
    ("AUD/USD", "Australian Dollar / US Dollar"),
    ("USD/CHF", "US Dollar / Swiss Franc"),
    ("NZD/USD", "New Zealand Dollar / US Dollar"),
    ("EUR/GBP", "Euro / British Pound"),
    ("EUR/JPY", "Euro / Japanese Yen"),
    ("GBP/JPY", "British Pound / Japanese Yen"),
];

const MASSIVE_INSTRUMENTS: &[(&str, &str)] = &[
    // Indices
    ("I:SPX", "S&P 500 Index"),
    ("I:NDX", "Nasdaq 100 Index"),
    ("I:DJI", "Dow Jones Industrial Average"),
    ("I:RUT", "Russell 2000 Index"),
    ("I:VIX", "Cboe Volatility Index"),
    ("I:COMP", "Nasdaq Composite Index"),
    ("I:NYA", "NYSE Composite Index"),
    ("I:OEX", "S&P 100 Index"),
    ("I:MID", "S&P MidCap 400 Index"),
    ("I:SML", "S&P SmallCap 600 Index"),
    // Forex & Spot Metals
    ("C:EURUSD", "Euro / US Dollar"),
    ("C:GBPUSD", "British Pound / US Dollar"),
    ("C:USDJPY", "US Dollar / Japanese Yen"),
    ("C:USDCAD", "US Dollar / Canadian Dollar"),
    ("C:AUDUSD", "Australian Dollar / US Dollar"),
    ("C:USDCHF", "US Dollar / Swiss Franc"),
    ("C:NZDUSD", "New Zealand Dollar / US Dollar"),
    ("C:EURGBP", "Euro / British Pound"),
    ("C:EURJPY", "Euro / Japanese Yen"),
    ("C:GBPJPY", "British Pound / Japanese Yen"),
    ("C:XAUUSD", "Gold Spot / US Dollar"),
    ("C:XAGUSD", "Silver Spot / US Dollar"),
    // Crypto
    ("X:BTCUSD", "Bitcoin / US Dollar"),
    ("X:ETHUSD", "Ethereum / US Dollar"),
    ("X:SOLUSD", "Solana / US Dollar"),
    ("X:XRPUSD", "XRP / US Dollar"),
    ("X:DOGEUSD", "Dogecoin / US Dollar"),
    ("X:ADAUSD", "Cardano / US Dollar"),
    ("X:AVAXUSD", "Avalanche / US Dollar"),
    ("X:LINKUSD", "Chainlink / US Dollar"),
    ("X:LTCUSD", "Litecoin / US Dollar"),
    ("X:BCHUSD", "Bitcoin Cash / US Dollar"),
];

fn bare_key(symbol: &str) -> &str {
    let s = symbol
        .strip_prefix('/')
        .or_else(|| symbol.strip_prefix('$'))
        .or_else(|| symbol.strip_prefix("I:"))
        .or_else(|| symbol.strip_prefix("C:"))
        .or_else(|| symbol.strip_prefix("X:"))
        .unwrap_or(symbol);
    s.strip_suffix("1!").unwrap_or(s)
}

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
                .any(|c| c.is_control() || matches!(c, '=' | '?' | '#' | '@'))
        {
            return Ok(Found::none());
        }
        if !self.keys.equity_configured(Self::ID) {
            return Err(Self::error(ErrorKind::MissingKey));
        }
        let upper = query.to_ascii_uppercase();
        let needle_clean = bare_key(&upper).replace(['/', '-'], "");
        let needle = query.as_bytes();
        let mut hits = Vec::new();
        let mut extra_exact = false;

        // First match curated non-stock broker instruments (futures, indices, forex, crypto).
        let curated = if MASSIVE {
            MASSIVE_INSTRUMENTS
        } else {
            SCHWAB_INSTRUMENTS
        };
        let mut extra_best: [Vec<(&str, &str)>; 4] = std::array::from_fn(|_| Vec::new());
        for &(symbol, name) in curated {
            let bare = bare_key(symbol).replace('/', "");
            let name_bytes = name.as_bytes();
            let priority = if symbol == upper || (!needle_clean.is_empty() && bare == needle_clean)
            {
                0
            } else if symbol.starts_with(&upper)
                || (!needle_clean.is_empty() && bare.starts_with(&needle_clean))
            {
                1
            } else if name_bytes
                .get(..needle.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(needle))
            {
                2
            } else if (!needle_clean.is_empty() && bare.contains(&needle_clean))
                || name_bytes
                    .windows(needle.len())
                    .any(|w| w.eq_ignore_ascii_case(needle))
            {
                3
            } else {
                continue;
            };
            if priority == 0 && symbol == upper {
                extra_exact = true;
            }
            if extra_best[priority].len() < WIDE_HITS {
                extra_best[priority].push((symbol, name));
            }
        }
        // Company and index names can include an ampersand, e.g. S&P 500.
        // Name searches stay in the local directory, never in a provider URL.
        // Keep an exact broker alias first, but list actual directory entries
        // ahead of incidental substring matches in the multi-asset shortcuts.
        let mut related = Vec::new();
        let exact_count = extra_best[0].len();
        for (i, (symbol, name)) in extra_best.into_iter().flatten().take(WIDE_HITS).enumerate() {
            let target = if i < exact_count {
                &mut hits
            } else {
                &mut related
            };
            target.push(SearchResult::new(
                Self::ID,
                format!("{symbol}{NAME_SEPARATOR}{name}"),
                symbol,
            ));
        }

        // Direct pass-through for typed multi-asset broker symbols (e.g. `/ESZ26`, `$CUSTOM`, `I:NDX`).
        let direct_multi = !extra_exact
            && !valid_ticker(&upper)
            && valid_ticker_for(MASSIVE, &upper)
            && !hits.iter().any(|h| h.full_symbol == upper);
        if direct_multi {
            hits.push(SearchResult::new(Self::ID, &upper, &upper));
        }

        // Match US equity directory listings using existing class-share normalization.
        // Skip directory lookup when user explicitly entered a broker prefix (`/`, `$`, `I:`, `C:`, `X:`).
        let explicit_non_stock = upper.starts_with('/')
            || upper.starts_with('$')
            || upper.starts_with("I:")
            || upper.starts_with("C:")
            || upper.starts_with("X:");
        if !explicit_non_stock {
            let id = Self::ID.display_symbol(&query.replace(['-', '/'], "."));
            let directory = self.directory.listings(Self::ID);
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
            if direct && !hits.iter().any(|h| h.full_symbol == id) {
                hits.push(SearchResult::new(Self::ID, &id, &id));
            }
        }
        hits.extend(related);
        Ok(Found::answered(hits))
    }
}
