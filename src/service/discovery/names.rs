//! What a market's assets are called. A provider's own name always wins; where it lists none, the
//! name comes from a directory that fits the provider: coin directories for exchanges, never for
//! stocks, forex or DEX pools, whose tickers mean something else.

use super::coin_index::{self, CoinIndex};
use crate::service::cache::{display, memory};
use local_charts_market::venue::search::SearchResult;
use local_charts_market_core::DataSource;
use local_charts_market_core::market::asset_name::{
    AssetNames, company_name, currency_name, sanitize,
};
use local_charts_market_core::market::ibkr_listing::{self, Kind};
use local_charts_market_core::market::traditional::TraditionalAsset;
use local_charts_market_core::market::well_known;
use local_charts_market_core::{
    cache::{Budget, Class, Resident},
    lock::lock,
};
use std::collections::HashMap;
use std::sync::Arc;

/// A broker's full contract id is distinct even if a US feed or another
/// exchange lists something else under the same display ticker.
#[derive(Eq, Hash, PartialEq)]
struct CompanyId {
    ibkr: bool,
    symbol: String,
}

impl CompanyId {
    fn new(source: DataSource, symbol: &str) -> Self {
        Self {
            ibkr: source == DataSource::Ibkr,
            symbol: symbol.trim().to_uppercase(),
        }
    }
}

#[derive(Default)]
struct Companies {
    // TWS can supply a description only during a search. Once a listing
    // is used or restored, keep that one name for the session. Unused
    // search results and listings with a lookup endpoint stay evictable.
    used_ibkr: HashMap<String, String>,
    names: HashMap<CompanyId, Resident<String>>,
    until_sweep: usize,
}

static STOCK_COMPANIES: std::sync::LazyLock<std::sync::Mutex<Companies>> =
    std::sync::LazyLock::new(Default::default);

impl Companies {
    fn remember(&mut self, pool: &Budget, id: CompanyId, name: String) {
        if id.ibkr
            && let Some(known) = self.used_ibkr.get_mut(&id.symbol)
        {
            *known = name;
            return;
        }
        // Amortize sweeping weak keys across searches.
        if self.until_sweep == 0 {
            self.names.retain(|_, name| name.is_resident());
            self.until_sweep = self.names.len().max(256);
        }
        self.until_sweep -= 1;
        let value = Arc::new(name);
        display::show(&value);
        let bytes = size_of::<(CompanyId, String)>() + id.symbol.capacity() + value.capacity();
        self.names.insert(id, pool.keep(Class::Text, bytes, value));
    }

    fn company(&mut self, id: &CompanyId) -> Option<String> {
        if id.ibkr {
            if let Some(known) = self.used_ibkr.get(&id.symbol) {
                return Some(known.clone());
            }
            let value = self.names.remove(id)?.get()?;
            self.used_ibkr.insert(id.symbol.clone(), (*value).clone());
            return Some((*value).clone());
        }
        let value = self.names.get(id)?.get()?;
        display::show(&value);
        Some((*value).clone())
    }
}

/// The picker appends identity details to some IBKR descriptions. Only
/// strip a suffix that agrees with the actual listing, never part of a name.
pub(crate) fn listed_company(hit: &SearchResult) -> Option<&str> {
    let company = hit.company()?;
    if hit.source != DataSource::Ibkr {
        return Some(company);
    }
    let full = hit.full_symbol.trim();
    let Some(id) = ibkr_listing::parse(full) else {
        return (!full.is_empty()
            && !full.contains('@')
            && full.eq_ignore_ascii_case(hit.ticker()))
        .then_some(company);
    };
    if !id.ticker.eq_ignore_ascii_case(hit.ticker()) {
        return None;
    }
    let suffix = if id.kind == Kind::Stock {
        format!(" · {} · {}", id.exchange, id.currency)
    } else {
        format!(" · {} · {} · {}", id.kind.label(), id.exchange, id.currency)
    };
    let name = company.strip_suffix(&suffix).unwrap_or(company).trim();
    (!name.is_empty()).then_some(name)
}

/// Keeps the company of every stock among `hits`.
pub fn remember_stock_companies(hits: &[SearchResult]) {
    let names: Vec<_> = hits
        .iter()
        .filter(|hit| hit.source.is_named_by_listing(&hit.full_symbol))
        .filter_map(|hit| {
            let company = listed_company(hit)?;
            let symbol = if hit.source == DataSource::Ibkr {
                &hit.full_symbol
            } else {
                hit.ticker()
            };
            Some((CompanyId::new(hit.source, symbol), company.to_owned()))
        })
        .collect();
    if !names.is_empty() {
        let mut companies = lock(&STOCK_COMPANIES);
        for (id, name) in names {
            companies.remember(memory(), id, name);
        }
    }
}

/// A saved pick can supply a name before any fresh search. It never
/// overwrites a newer result from a different tab.
pub(crate) fn restore_ibkr_company(hit: &SearchResult) {
    if hit.source == DataSource::Ibkr
        && let Some(company) = listed_company(hit)
    {
        let id = CompanyId::new(hit.source, &hit.full_symbol);
        let mut companies = lock(&STOCK_COMPANIES);
        if companies.company(&id).is_none() {
            companies.used_ibkr.insert(id.symbol, company.to_owned());
        }
    }
}

/// The company trading as `ticker`: one a search named, else a well-known one, else the index,
/// future or currency pair of that id.
pub fn stock_company(source: DataSource, ticker: &str) -> Option<String> {
    let id = CompanyId::new(source, ticker);
    let held = lock(&STOCK_COMPANIES).company(&id);
    let ticker = id.symbol;
    held.or_else(|| well_known::company(&ticker).map(str::to_owned))
        .or_else(|| source.index(&ticker).map(|index| index.name.to_owned()))
        .or_else(|| {
            source
                .contract(&ticker)
                .map(|contract| contract.name.to_owned())
        })
}

/// Asset names by upper-case ticker, as the exchanges that publish them list their markets.
pub type Listed = HashMap<String, String>;

/// By exchange, the perpetuals its list says are not coins, by symbol. An exchange whose list has
/// not been had is missing, not empty.
pub type Traditional = HashMap<DataSource, HashMap<String, TraditionalAsset>>;

/// The names gathered from elsewhere than the market's own provider. Empty until loaded, which
/// only leaves some names unknown.
#[derive(Clone, Default)]
pub struct Directory {
    pub coins: Arc<CoinIndex>,
    pub listed: Arc<Listed>,
    pub traditional: Arc<Traditional>,
}

impl Directory {
    /// What `result`'s two sides are called, as far as anything says.
    pub fn names(&self, result: &SearchResult) -> AssetNames {
        let own = (*result.names).clone();
        let base = result.base_asset();
        let quote = result.quote_asset();
        match result.source {
            // A series is named by whoever made it.
            DataSource::Custom => AssetNames {
                base: own.base.or_else(|| result.company().and_then(sanitize)),
                quote: own.quote,
            },
            // Only the broker's description names its symbol.
            DataSource::MetaTrader => AssetNames {
                base: own.base.or_else(|| result.company().and_then(sanitize)),
                quote: own.quote,
            },
            // A third party's market may carry a coin's ticker without being that coin: only
            // what its dex calls it names it.
            DataSource::Hyperliquid if result.source.is_builder_market(&result.full_symbol) => {
                AssetNames {
                    base: own.base.or_else(|| result.company().and_then(sanitize)),
                    quote: own.quote,
                }
            }
            // A stock or commodity under a coin's ticker: only its listing names it, and
            // until that is had nothing says the perpetual is a coin's.
            source
                if source.may_be_traditional(&result.full_symbol)
                    && self.traditional_listing(source, &result.full_symbol) != Listing::Coin =>
            {
                let asset = match self.traditional_listing(source, &result.full_symbol) {
                    Listing::Traditional(asset) => Some(asset),
                    _ => None,
                };
                AssetNames {
                    base: own.base.or_else(|| {
                        let asset = asset?;
                        let ticker = asset.us_ticker.as_deref();
                        asset
                            .name
                            .clone()
                            .or_else(|| stock_company(DataSource::Yahoo, ticker?))
                    }),
                    quote: own.quote.or_else(|| self.quote_name(quote.as_deref()?)),
                }
            }
            DataSource::Binance
            | DataSource::Coinbase
            | DataSource::Okx
            | DataSource::Kraken
            | DataSource::Bybit
            | DataSource::Bitget
            | DataSource::KuCoin
            | DataSource::BingX
            | DataSource::Gate
            | DataSource::Mexc
            | DataSource::Bitvavo
            | DataSource::Bitstamp
            | DataSource::Bitpanda
            | DataSource::Robinhood
            | DataSource::Hyperliquid => AssetNames {
                base: own.base.or_else(|| {
                    let multiple = result.source.multiple_of(&result.full_symbol);
                    self.coin(multiple.as_deref().unwrap_or(&base))
                }),
                quote: own.quote.or_else(|| self.quote_name(quote.as_deref()?)),
            },
            DataSource::CoinGecko => AssetNames {
                base: own
                    .base
                    .or_else(|| self.coins.by_id(&result.full_symbol)?.name.clone())
                    .or_else(|| sanitize(&title_case(&result.full_symbol))),
                quote: None,
            },
            // A pool's tokens name themselves; a ticker would name a different token.
            DataSource::DexScreener => own,
            DataSource::Alpaca
            | DataSource::Yahoo
            | DataSource::Ibkr
            | DataSource::Schwab
            | DataSource::Massive
            | DataSource::Vci
            | DataSource::Moex => AssetNames {
                base: result
                    .company()
                    .map(company_name)
                    .or_else(|| well_known::company(result.ticker()).map(str::to_owned))
                    .or_else(|| {
                        let index = result.source.index(&result.full_symbol)?;
                        Some(index.name.to_owned())
                    })
                    .or_else(|| {
                        let contract = result.source.contract(&result.full_symbol)?;
                        Some(contract.name.to_owned())
                    })
                    .or_else(|| Some(result.source.option(&result.full_symbol)?.name())),
                quote: None,
            },
            // The forex sources' own names describe the whole instrument ("Germany 30", "Gold").
            DataSource::Oanda | DataSource::Tiingo | DataSource::Biquote if own.base.is_some() => {
                own
            }
            DataSource::Oanda | DataSource::Tiingo | DataSource::Biquote => AssetNames {
                base: currency_name(&base).map(str::to_owned),
                quote: quote
                    .and_then(|quote| currency_name(&quote))
                    .map(str::to_owned),
            },
            // A share is its company; a pair or a coin has the names its list gives each side.
            DataSource::TwelveData | DataSource::DxFeed if result.company().is_some() => {
                AssetNames {
                    base: result.company().map(company_name),
                    quote: None,
                }
            }
            DataSource::TwelveData | DataSource::DxFeed => AssetNames {
                base: own.base.or_else(|| {
                    currency_name(&base)
                        .map(str::to_owned)
                        .or_else(|| self.coin(&base))
                }),
                quote: own.quote.or_else(|| self.quote_name(quote.as_deref()?)),
            },
            DataSource::Deriv => AssetNames {
                base: result
                    .source
                    .synthetic(&result.full_symbol)
                    .map(|index| index.name.to_owned())
                    .or_else(|| result.company().and_then(sanitize)),
                quote: None,
            },
            // The list's own name describes the whole index: there is no pair to name.
            DataSource::CryptoCap => AssetNames {
                base: result
                    .source
                    .crypto_cap(&result.full_symbol)
                    .map(|cap| cap.name.to_owned()),
                quote: None,
            },
            DataSource::Polymarket
            | DataSource::Kalshi
            | DataSource::CoinMarketCap
            | DataSource::Formula => AssetNames::default(),
        }
    }

    fn traditional_listing(&self, source: DataSource, symbol: &str) -> Listing<'_> {
        match self.traditional.get(&source) {
            None => Listing::Unknown,
            Some(listed) => listed
                .get(symbol)
                .map_or(Listing::Coin, Listing::Traditional),
        }
    }

    /// The name of what a pair is priced in.
    fn quote_name(&self, quote: &str) -> Option<String> {
        currency_name(quote)
            .map(str::to_owned)
            .or_else(|| self.coin(quote))
    }

    /// The name of the coin or currency trading as `ticker` on an exchange. The coin directories
    /// come first: `MNT` there is a coin, not the tugrik.
    fn coin(&self, ticker: &str) -> Option<String> {
        self.coins
            .by_symbol(ticker)
            .and_then(|coin| coin.name.clone())
            .or_else(|| self.listed.get(&ticker.to_uppercase()).cloned())
            .or_else(|| currency_name(ticker).map(str::to_owned))
    }
}

/// What a perpetual's exchange list says of it.
#[derive(PartialEq)]
enum Listing<'a> {
    Coin,
    Traditional(&'a TraditionalAsset),
    Unknown,
}

/// The top coins by market cap. Blocks, and may wait for a rate-limit slot.
pub fn load_coins() -> Arc<CoinIndex> {
    coin_index::load().0
}

/// The names the venues that publish them list with their markets, as `(ticker, name)` pairs from
/// their day-long market lists; the first venue to name a ticker keeps it.
pub fn listed(names: impl IntoIterator<Item = (String, String)>) -> Arc<Listed> {
    let mut listed = Listed::new();
    for (ticker, name) in names {
        if let Some(name) = sanitize(&name) {
            listed.entry(ticker).or_insert(name);
        }
    }
    Arc::new(listed)
}

/// `wrapped-bitcoin` → `Wrapped Bitcoin`.
fn title_case(id: &str) -> String {
    id.split('-')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market::venue::search::NAME_SEPARATOR;

    fn directory() -> Directory {
        Directory {
            coins: Arc::new(CoinIndex::of(&[
                ("bitcoin", "btc", "Bitcoin"),
                ("mantle", "mnt", "Mantle"),
                ("terra-luna", "lunc", "Terra Luna Classic"),
                ("terra-luna-2", "luna", "Terra"),
            ])),
            listed: Arc::new(Listed::from([("PEPE".to_owned(), "Pepe".to_owned())])),
            traditional: Arc::default(),
        }
    }

    fn names(result: SearchResult) -> (Option<String>, Option<String>) {
        let names = directory().names(&result);
        (names.base, names.quote)
    }

    fn pair(source: DataSource, symbol: &str, base: &str, quote: &str) -> SearchResult {
        SearchResult::new(source, symbol, symbol).pair(base, quote)
    }

    fn some(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    #[test]
    fn a_stock_perpetual_is_named_by_its_listing_and_never_by_a_coin() {
        let perpetual = |symbol| pair(DataSource::Binance, symbol, "BTC", "USDT");
        let listed = TraditionalAsset {
            us_ticker: None,
            name: some("Gold"),
        };
        let mut directory = directory();
        // Until the exchange's list is had, a perpetual may be anything.
        assert_eq!(directory.names(&perpetual("BTCUSDT.P")).base, None);
        directory.traditional = Arc::new(Traditional::from([(
            DataSource::Binance,
            HashMap::from([("XAUUSDT.P".to_owned(), listed)]),
        )]));
        let base = |symbol| directory.names(&perpetual(symbol)).base;
        assert_eq!(base("BTCUSDT.P"), some("Bitcoin"));
        assert_eq!(base("XAUUSDT.P"), some("Gold"));
    }

    #[test]
    fn a_builder_market_is_named_by_its_dex_and_never_by_a_coin() {
        let market =
            |label: &str| names(SearchResult::new(DataSource::Hyperliquid, label, "xyz:BTC"));
        let named = format!("xyz:BTC{NAME_SEPARATOR}Gold (BTC)");
        assert_eq!(market(&named), (some("Gold (BTC)"), None));
        assert_eq!(market("xyz:BTC"), (None, None));
    }

    #[test]
    fn an_exchange_without_names_borrows_them_by_ticker() {
        use DataSource::Binance;
        assert_eq!(
            names(pair(Binance, "BTCUSDT", "BTC", "USDT")),
            (some("Bitcoin"), some("Tether"))
        );
        assert_eq!(
            names(pair(Binance, "PEPEEUR", "PEPE", "EUR")),
            (some("Pepe"), some("Euro"))
        );
        assert_eq!(
            names(pair(Binance, "MNTUSDT", "MNT", "USDT")).0,
            some("Mantle")
        );
        // A recent from before pairs were stored still names itself.
        assert_eq!(
            names(SearchResult::new(Binance, "BTCUSDT", "BTCUSDT")),
            (some("Bitcoin"), some("Tether"))
        );
    }

    #[test]
    fn krakens_luna_is_luna_classic_and_not_the_new_terra() {
        assert_eq!(
            names(pair(DataSource::Kraken, "LUNA/USD", "LUNA", "USD")).0,
            some("Terra Luna Classic")
        );
        assert_eq!(
            names(pair(DataSource::Binance, "LUNAUSDT", "LUNA", "USDT")).0,
            some("Terra")
        );
    }

    #[test]
    fn a_provider_s_own_name_wins() {
        let result =
            pair(DataSource::Gate, "BTC_USDT", "BTC", "USDT").named(Some("Big Coin"), None);
        assert_eq!(names(result).0, some("Big Coin"));
    }

    #[test]
    fn a_pool_a_stock_and_forex_never_borrow_a_coin_s_name() {
        assert_eq!(
            names(pair(DataSource::DexScreener, "BTC/USDC", "BTC", "USDC")),
            (None, None)
        );
        assert_eq!(
            names(SearchResult::new(
                DataSource::Alpaca,
                "BTC — Grayscale Bitcoin Mini Trust",
                "BTC"
            )),
            (some("Grayscale Bitcoin Mini Trust"), None)
        );
        assert_eq!(
            names(pair(DataSource::Oanda, "EUR_USD", "EUR", "USD")),
            (some("Euro"), some("US Dollar"))
        );
        assert_eq!(
            names(pair(DataSource::Oanda, "BTC_USD", "BTC", "USD")).0,
            None
        );
    }

    #[test]
    fn a_stock_and_a_coin_id_are_named_without_a_search() {
        assert_eq!(
            names(SearchResult::new(DataSource::Alpaca, "AAPL", "AAPL")).0,
            some("Apple Inc.")
        );
        assert_eq!(
            names(SearchResult::new(DataSource::CoinGecko, "BTC", "bitcoin")).0,
            some("Bitcoin")
        );
        assert_eq!(
            names(SearchResult::new(
                DataSource::CoinGecko,
                "WBTC",
                "wrapped-bitcoin"
            ))
            .0,
            some("Wrapped Bitcoin")
        );
    }

    #[test]
    fn a_stock_searched_for_keeps_its_company_for_the_chart_that_later_carries_only_its_ticker() {
        remember_stock_companies(&[
            SearchResult::new(DataSource::Yahoo, "ZZQX — Zed Quartz Inc.", "ZZQX"),
            SearchResult::new(DataSource::Binance, "ZZBTC — Not A Stock", "ZZBTC"),
        ]);
        assert_eq!(
            stock_company(DataSource::Alpaca, "zzqx").as_deref(),
            Some("Zed Quartz Inc.")
        );
        assert_eq!(stock_company(DataSource::Alpaca, "ZZBTC"), None);
        // Without a search, a well-known company still has its name.
        assert_eq!(
            stock_company(DataSource::Alpaca, "aapl").as_deref(),
            Some("Apple Inc.")
        );
        let ibkr = DataSource::Ibkr;
        let international = "ZZQX@TSE.CAD.777";
        let future = "ZZQX@CME.USD.FUT.110";
        remember_stock_companies(&[
            SearchResult::new(ibkr, "ZZQX — Broker US", "ZZQX"),
            SearchResult::new(ibkr, "ZZQX — Quartz · Canada · TSE · CAD", international),
            SearchResult::new(ibkr, "ZZQX — Quartz future", future),
            SearchResult::new(ibkr, "OTHER — Wrong identity", international),
        ]);
        restore_ibkr_company(&SearchResult::new(ibkr, "ZZQX — Older name", international));
        assert_eq!(stock_company(ibkr, "zzqx").as_deref(), Some("Broker US"));
        assert_eq!(
            stock_company(ibkr, international).as_deref(),
            Some("Quartz · Canada")
        );
        assert_eq!(
            stock_company(ibkr, future).as_deref(),
            Some("Quartz future")
        );
        assert_eq!(stock_company(ibkr, "ZZQX@TSE.CAD.778"), None);
        assert_eq!(stock_company(ibkr, "ZZQX@CME.USD.CONTFUT.110"), None);
        assert_eq!(
            stock_company(DataSource::Yahoo, "zzqx").as_deref(),
            Some("Zed Quartz Inc.")
        );
    }

    #[test]
    fn an_ibkr_listing_keeps_its_only_company_name_when_its_tab_returns() {
        let pool = Budget::new(300);
        let id = || CompanyId::new(DataSource::Ibkr, "ABC@NYS.USD.123");
        let mut names = Companies::default();
        names.remember(&pool, id(), "ABC Inc".into());
        assert_eq!(names.company(&id()).as_deref(), Some("ABC Inc"));
        // No visible chart pins the name, and another tab fills the idle allowance.
        let _more = pool.keep(Class::Text, 300, Arc::new([0u8; 300]));
        pool.trim();
        assert_eq!(names.company(&id()).as_deref(), Some("ABC Inc"));
        names.remember(&pool, id(), "ABC Holdings".into());
        assert_eq!(names.company(&id()).as_deref(), Some("ABC Holdings"));
    }

    #[test]
    fn the_displayed_listing_keeps_its_name_until_the_frame_changes() {
        let pool = Budget::new(300);
        let id = || CompanyId::new(DataSource::Yahoo, "ABC");
        let mut names = Companies::default();
        let mut window = display::Window::default();
        let (wake, _) = crate::service::notify::counting::counter();
        window.begin(wake.clone());
        names.remember(&pool, id(), "ABC Inc".into());
        let _pressure = pool.keep(Class::Text, 300, Arc::new([0u8; 300]));
        window.end();
        pool.trim();
        window.begin(wake.clone());
        assert_eq!(names.company(&id()).as_deref(), Some("ABC Inc"));
        window.end();
        pool.trim();
        assert_eq!(names.company(&id()).as_deref(), Some("ABC Inc"));
        window.begin(wake);
        window.end();
        // Newer and idle, and the whole of the room: a name nobody shows goes first.
        let _more = pool.keep(Class::Text, 300, Arc::new([0u8; 300]));
        assert_eq!(names.company(&id()), None);
    }
}
