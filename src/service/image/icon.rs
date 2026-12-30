//! Coin and company artwork, resolved the way the Swift app's `IconResolver` does: a chain of
//! sources, widest coverage last, with a positive and a negative cache.
//!
//! 1. the cached answer for `(source, ticker)`, positive or negative (a miss is remembered for
//!    a day, so a card that has none does not re-walk the chain every frame);
//! 2. a snapshot of the top coins by market cap, indexed by symbol *and* by coin id;
//! 3. a source-specific lookup (CoinGecko by coin id, DEXScreener by pair address);
//! 4. CoinGecko `/search`, which reaches every coin it lists;
//! 5. a static icon set, for long-established symbols the APIs could not place.
//!
//! Answers are persisted (`cache::lookup`, namespace `icon_url`): a relaunch knows each market's
//! artwork — and each clean miss — without walking the chain again, with disk reads on workers. A stored artwork older than `URL_TTL` is used as it is and re-resolved in the
//! background; a *failed* lookup is never stored. The image bytes behind a URL are cached
//! separately (`image::loader`).
//!
//! Equities (every stock source: Alpaca, Yahoo), and the perpetuals an exchange lists as
//! something other than a coin, are kept out of every coin-oriented step: an absent logo must become a
//! monogram, never a plausible but wrong crypto match. Polymarket artwork is looked up by
//! token; the other prediction markets have none. Callers draw a monogram until `artwork` has an answer.

use crate::service::cache::{
    display,
    lookup::{self, Hit, LookupCache},
    memory,
};
use crate::service::discovery::coin_index;
use local_charts_market::venue::coins::CoinDirectory;
use local_charts_market_core::DataSource;
use local_charts_market_core::cache::{Class as CacheClass, Resident};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::crypto_cap::Art;
use local_charts_market_core::market::emblem::Mark;
use local_charts_market_core::market::grammar::biquote::Class;
use local_charts_market_core::market::yahoo_listing;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const STATIC_CDN: &str =
    "https://raw.githubusercontent.com/spothq/cryptocurrency-icons/master/128/color";
/// Company artwork by ticker, widest first (ETFs, share classes and newer listings such as
/// Anthropic's `ANT`; 41 of 41 sampled tickers, 2026-12-02). A 404 for a ticker it does not know.
const STOCK_CDN: &str = "https://financialmodelingprep.com/image-stock";
/// What `STOCK_CDN` lacks or if it goes away: 29 of the same 41, no ETF or share class.
const STOCK_FALLBACK_CDN: &str = "https://raw.githubusercontent.com/nvstly/icons/main/ticker_icons";
const DEXSCREENER: &str = "https://api.dexscreener.com/latest/dex";
/// Round country flags (HatScripts/circle-flags, MIT), at the commit they were checked at.
const FLAGS: &str = "https://raw.githubusercontent.com/HatScripts/circle-flags/0f94d537e974943ed747e05f9f2c97b4320f85b4/flags";
/// The coins the forex sources quote beside their currencies.
const FOREX_COINS: [&str; 4] = ["bch", "btc", "eth", "ltc"];

/// Persisted answers: `(source, ticker) → artwork URL`.
const URL_NAMESPACE: &str = "icon_url";
/// The lookup namespaces to warm on a worker at launch.
pub const NAMESPACES: [&str; 2] = [URL_NAMESPACE, coin_index::NAMESPACE];
/// How long a found artwork is trusted before it is re-resolved in the background.
const URL_TTL: Duration = Duration::from_secs(30 * 86_400);
/// How long an exhausted lookup is remembered before the chain runs again.
const NEGATIVE_TTL: Duration = Duration::from_secs(86_400);
/// How soon a lookup that *failed* (offline, rate-limited) is tried again. A clean miss waits
/// out `NEGATIVE_TTL`; a failure says nothing about whether the coin has artwork.
const FAILURE_RETRY: Duration = Duration::from_secs(180);
/// Longest string still plausibly a ticker; anything longer is a contract address.
const MAX_SYMBOL_LENGTH: usize = 12;
/// Maximum number of icon entries kept in memory.
const MAX_CACHE_ENTRIES: usize = 2_048;

#[derive(Default)]
struct Entry {
    url: Option<Resident<String>>,
    resolving: Option<Arc<display::Delivery>>,
    /// Not asked again before this: a day after a clean miss, a few minutes after a failure.
    retry_after: Option<Instant>,
    /// `url` came from storage past `URL_TTL`: show it, but resolve again.
    revalidate: bool,
}

fn cache() -> &'static Mutex<HashMap<String, Entry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ensure_entry(cache: &mut HashMap<String, Entry>, key: String) -> &mut Entry {
    if !cache.contains_key(&key) && cache.len() >= MAX_CACHE_ENTRIES {
        let evicted = cache
            .iter()
            .find(|(_, entry)| {
                entry.resolving.is_none() && !entry.url.as_ref().is_some_and(Resident::is_resident)
            })
            .or_else(|| {
                cache.iter().find(|(_, entry)| {
                    entry.resolving.is_none()
                        && !entry.url.as_ref().is_some_and(Resident::is_pinned)
                })
            })
            .map(|(k, _)| k.clone());
        if let Some(evicted) = evicted {
            cache.remove(&evicted);
        }
    }
    cache.entry(key).or_default()
}

fn key(source: DataSource, ticker: &str) -> String {
    let key = format!("{}:{}", source.watchlist_slug(), ticker.to_lowercase());
    // Answers stored without asking the listing gave a stock a coin's picture.
    if source.may_be_traditional(ticker) {
        key + "#listed"
    } else {
        key
    }
}

impl Entry {
    fn current(&self, token: &Arc<display::Delivery>) -> bool {
        self.resolving
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(token, t))
    }

    fn waiting(&self) -> bool {
        self.retry_after.is_some_and(|when| Instant::now() < when)
    }

    fn url(&self) -> Option<Arc<String>> {
        self.url.as_ref()?.get()
    }

    fn set_url(&mut self, key: &str, url: String) -> Arc<String> {
        let value = Arc::new(url);
        self.url = Some(memory().keep(
            CacheClass::Text,
            key.len() + value.capacity() + size_of::<Entry>(),
            value.clone(),
        ));
        self.retry_after = None;
        value
    }

    fn seed(&mut self, key: &str, stored: Option<Hit<Option<String>>>) -> Option<Arc<String>> {
        match stored? {
            Hit {
                value: Some(url),
                fresh,
                ..
            } => {
                self.revalidate = !fresh;
                Some(self.set_url(key, url))
            }
            Hit {
                value: None, age, ..
            } => {
                if age < NEGATIVE_TTL {
                    self.retry_after = Some(Instant::now() + (NEGATIVE_TTL - age));
                }
                None
            }
        }
    }
}

/// The picture of the flag a mark of an emblem is drawn with, where it has one.
pub fn flag_url(mark: Mark) -> Option<String> {
    Some(format!("{FLAGS}/{}.svg", mark.flag()?))
}

/// The flag of the country with the two-letter `code`, in lower case.
pub fn country_flag_url(code: &str) -> String {
    format!(
        "{FLAGS}/{}.svg",
        local_charts_market_core::market::emblem::country_flag(code)
    )
}

/// Show warm answers immediately. A cold lookup goes to a worker even
/// when the answer is on disk. Keep showing expired artwork while the
/// worker revalidates it.
pub fn artwork(source: DataSource, ticker: &str, base: Option<&str>) -> Option<String> {
    // Synthetic desktop galleries must use monograms. Do not read or warm
    // the profile cache and do not queue a logo lookup for a sample symbol.
    #[cfg(test)]
    if std::env::var_os("DEGENVIEW_GALLERY_DIR").is_some() {
        return None;
    }
    let (url, request) = cached(source, ticker, cache(), lookup::shared());
    if let Some(token) = request {
        let key = key(source, ticker);
        let base = source
            .multiple_of(ticker)
            .unwrap_or_else(|| base.map_or_else(|| base_symbol(source, ticker), str::to_owned))
            .to_lowercase();
        let ticker = ticker.to_owned();
        crate::service::work_queue::IMAGES.submit(move || {
            load(cache(), lookup::shared(), &key, &token, || {
                resolve(source, &ticker, &base)
            });
            token.wake();
        });
    }
    let url = url?;
    display::show(&url);
    Some((*url).clone())
}

fn cached(
    source: DataSource,
    ticker: &str,
    cache: &Mutex<HashMap<String, Entry>>,
    store: &LookupCache,
) -> (Option<Arc<String>>, Option<Arc<display::Delivery>>) {
    if has_no_artwork(source, ticker) {
        return (None, None);
    }
    begin(cache, store, &key(source, ticker))
}

fn begin(
    cache: &Mutex<HashMap<String, Entry>>,
    store: &LookupCache,
    key: &str,
) -> (Option<Arc<String>>, Option<Arc<display::Delivery>>) {
    let mut cache = lock(cache);
    let entry = ensure_entry(&mut cache, key.to_owned());
    let mut url = entry.url();
    if let Some(job) = &entry.resolving {
        job.join();
        return (url, None);
    }
    if entry.waiting() {
        return (url, None);
    }
    if url.is_none() {
        url = entry.seed(key, store.peek(URL_NAMESPACE, key, URL_TTL));
    }
    if (url.is_some() && !entry.revalidate) || entry.waiting() {
        return (url, None);
    }
    let token = Arc::new(display::requested());
    entry.resolving = Some(token.clone());
    (url, Some(token))
}

fn load(
    cache: &Mutex<HashMap<String, Entry>>,
    store: &LookupCache,
    key: &str,
    token: &Arc<display::Delivery>,
    resolve: impl FnOnce() -> (Option<String>, bool),
) {
    // No disk access while holding the map the frame reads.
    let stored = store.get(URL_NAMESPACE, key, URL_TTL);
    let stale = {
        let mut cache = lock(cache);
        let Some(entry) = cache.get_mut(key).filter(|e| e.current(token)) else {
            return;
        };
        let url = entry.url().or_else(|| entry.seed(key, stored));
        if let Some(url) = &url {
            token.hold(url);
        }
        if (url.is_some() && !entry.revalidate) || entry.waiting() {
            entry.resolving = None;
            return;
        }
        url
    };
    if stale.is_some() {
        token.wake();
    }
    let (url, failed) = resolve();
    // A miss or failure never replaces the stale picture. A failed
    // search does not prove there is no artwork for this market.
    if url.is_some() || (!failed && stale.is_none()) {
        let answer = url.clone().map_or(Value::Null, Value::String);
        store.put_if(URL_NAMESPACE, key, answer, || {
            lock(cache).get(key).is_some_and(|e| e.current(token))
        });
    }
    let mut cache = lock(cache);
    if let Some(entry) = cache.get_mut(key).filter(|e| e.current(token)) {
        entry.resolving = None;
        entry.revalidate = false;
        if let Some(url) = url {
            token.hold(&entry.set_url(key, url));
        } else if stale.is_none() {
            entry.retry_after =
                Some(Instant::now() + if failed { FAILURE_RETRY } else { NEGATIVE_TTL });
        }
    }
}

/// Forgets everything held in memory (after the disk cache was cleared). Markets on screen
/// resolve again on their next frame.
pub fn clear_memory() {
    if let Ok(mut guard) = cache().lock() {
        guard.clear();
    }
    if let Ok(mut lookups) = symbol_lookups().lock() {
        lookups.clear();
    }
    coin_index::clear();
}

/// The symbol reduced to its base asset, used by the symbol-keyed steps of the chain.
fn base_symbol(source: DataSource, symbol: &str) -> String {
    match source {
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
        | DataSource::Hyperliquid
        | DataSource::Biquote
        | DataSource::TwelveData
        | DataSource::DxFeed
        | DataSource::MetaTrader => source.base_asset(symbol).to_lowercase(),
        _ => symbol.to_lowercase(),
    }
}

/// A forex source's market that is no coin. A grain or a bond of one would otherwise take the
/// artwork of a coin that happens to share its name.
fn has_no_artwork(source: DataSource, ticker: &str) -> bool {
    source.is_forex() && !FOREX_COINS.contains(&source.base_asset(ticker).to_lowercase().as_str())
}

// MARK: Chain

/// The artwork for a market and whether a step *failed* on the way (so the miss is not final).
fn resolve(source: DataSource, ticker: &str, base: &str) -> (Option<String>, bool) {
    // A Polymarket token names its own artwork; Kalshi has none.
    if source == DataSource::Polymarket {
        return match crate::service::wiring::venues()
            .polymarket
            .artwork_for_token(ticker)
        {
            Ok(url) => (url, false),
            Err(()) => (None, true),
        };
    }
    // The other prediction markets have no coin behind them, a CoinMarketCap card is an index, and
    // a formula is no one asset.
    if source.is_prediction_market()
        || matches!(source, DataSource::CoinMarketCap | DataSource::Formula)
    {
        return (None, false);
    }
    // A market cap has no artwork; a dominance is a share of one coin, whose artwork it wears.
    if source == DataSource::CryptoCap {
        return match source.crypto_cap(ticker).map(|cap| cap.art) {
            Some(Art::Coin(coin)) => resolve(
                DataSource::Binance,
                &format!("{coin}USDT"),
                &coin.to_lowercase(),
            ),
            _ => (None, false),
        };
    }
    // A Vietnamese or a Russian share has no artwork service: a coin sharing its ticker would lend
    // it the coin's picture, and a US logo service would fetch the wrong company. A synthetic
    // index has nothing behind it: its emblem is put together.
    if matches!(
        source,
        DataSource::Vci | DataSource::Moex | DataSource::Deriv
    ) {
        return (None, false);
    }
    if has_no_artwork(source, ticker) {
        return (None, false);
    }
    if source.trades_us_session() {
        return stock_icon(&company_ticker(source, ticker));
    }
    match source.market_class(ticker) {
        Some(Class::Stock) => return stock_icon(ticker),
        // No coin and no company stands behind a currency pair or an index.
        Some(Class::Forex | Class::Index) => return (None, false),
        Some(Class::Crypto) | None => {}
    }
    // A share or a commodity under a coin's ticker would take that coin's artwork.
    if source.is_builder_market(ticker) {
        return (None, false);
    }
    // Nor does a perpetual its exchange lists as a stock, commodity or currency: only the listing
    // tells it from a coin's, and while that cannot be had neither picture is safe.
    if source.may_be_traditional(ticker)
        && let Some(listings) = crate::service::for_source(source).traditional()
    {
        match listings.traditional_listing(ticker) {
            Ok(Some(asset)) => {
                return asset
                    .us_ticker
                    .map_or((None, false), |ticker| stock_icon(&ticker));
            }
            Ok(None) => {}
            Err(_) => return (None, true),
        }
    }
    let mut symbol = base.to_owned();
    let mut failed = false;

    // 1. Market snapshot: Binance/Coinbase base symbols and top-ranked coin ids.
    let (coins, coins_failed) = coin_index::load();
    failed |= coins_failed;
    let by_source = match source {
        DataSource::CoinGecko => coins.by_id(ticker).or_else(|| coins.by_symbol(&symbol)),
        _ => coins.by_symbol(&symbol),
    };
    if let Some(coin) = by_source {
        return (Some(coin.image.clone()), false);
    }

    // 2. Source-specific lookups.
    match source {
        DataSource::CoinGecko => match coingecko_icon_by_id(ticker) {
            Ok(Some(url)) => return (Some(url), false),
            Ok(None) => {}
            Err(()) => failed = true,
        },
        DataSource::DexScreener => match dex_pair_icon(ticker) {
            Ok(Some(pair)) => {
                if let Some(url) = pair.image {
                    return (Some(url), false);
                }
                // The pair handed back a real ticker, so the symbol-keyed steps below have
                // something usable instead of a contract address.
                if let Some(resolved) = pair.base_symbol
                    && !resolved.is_empty()
                {
                    symbol = resolved.to_lowercase();
                    if let Some(coin) = coins.by_symbol(&symbol) {
                        return (Some(coin.image.clone()), false);
                    }
                }
            }
            Ok(None) => {}
            Err(()) => failed = true,
        },
        _ => {}
    }

    if !is_plausible_symbol(&symbol) {
        return (None, failed);
    }
    // 3 and 4 are shared by every market of the same base asset.
    let (url, symbol_failed) = resolve_symbol(&symbol);
    (url, failed || symbol_failed)
}

/// Symbol-shaped enough to be worth spending a search on.
fn is_plausible_symbol(symbol: &str) -> bool {
    !symbol.is_empty()
        && symbol.chars().count() <= MAX_SYMBOL_LENGTH
        && symbol.chars().all(char::is_alphanumeric)
}

// MARK: Symbol lookups (search, static set)

// The per-symbol lock serializes searches. A cleared map drops its
// reference, so even a late answer cannot replace a new search.
type Lookups = Mutex<HashMap<String, Arc<Mutex<Option<Lookup>>>>>;

enum Lookup {
    Found(Resident<String>),
    Miss { retry_after: Instant, failed: bool },
}

fn symbol_lookups() -> &'static Lookups {
    static LOOKUPS: OnceLock<Lookups> = OnceLock::new();
    LOOKUPS.get_or_init(Default::default)
}

fn resolve_symbol(symbol: &str) -> (Option<String>, bool) {
    search_once(symbol_lookups(), symbol, || {
        let searched = coingecko_search_icon(symbol);
        let failed = searched.is_err();
        let found = searched.ok().flatten().or_else(|| static_icon(symbol));
        let failed = failed && found.is_none();
        (found, failed)
    })
}

fn search_once(
    cache: &Lookups,
    symbol: &str,
    search: impl FnOnce() -> (Option<String>, bool),
) -> (Option<String>, bool) {
    let slot = {
        let mut slots = lock(cache);
        if slots.len() >= MAX_CACHE_ENTRIES && !slots.contains_key(symbol) {
            // A shared slot is in use. Never split a live flight.
            if let Some(old) = slots
                .iter()
                .find(|(_, v)| Arc::strong_count(v) == 1)
                .map(|(k, _)| k.clone())
            {
                slots.remove(&old);
            }
        }
        slots.entry(symbol.to_owned()).or_default().clone()
    };
    let mut answer = lock(&slot);
    match &*answer {
        Some(Lookup::Found(url)) => {
            if let Some(url) = url.get() {
                return (Some((*url).clone()), false);
            }
        }
        Some(Lookup::Miss {
            retry_after,
            failed,
        }) if Instant::now() < *retry_after => return (None, *failed),
        _ => {}
    }
    let (found, failed) = search();
    *answer = Some(match &found {
        Some(url) => Lookup::Found(memory().keep(
            CacheClass::Text,
            url.len() + symbol.len() + size_of::<Lookup>(),
            Arc::new(url.clone()),
        )),
        None => Lookup::Miss {
            retry_after: Instant::now() + if failed { FAILURE_RETRY } else { NEGATIVE_TTL },
            failed,
        },
    });
    (found, failed)
}

/// The biggest coin CoinGecko lists under `base`, which reaches every listed coin.
fn coingecko_search_icon(base: &str) -> Result<Option<String>, ()> {
    coin_directory()?.artwork_for_symbol(base).map_err(|_| ())
}

/// What CoinGecko says about coins: its venue's, asked through the registry.
fn coin_directory() -> Result<&'static dyn CoinDirectory, ()> {
    crate::service::for_source(DataSource::CoinGecko)
        .coins()
        .ok_or(())
}

/// A plain file in a public repo: no API, no rate limit, 404 on miss. The 404 is checked here
/// so an unknown symbol never caches a broken image reference.
fn static_icon(symbol: &str) -> Option<String> {
    verified(format!("{STATIC_CDN}/{}.png", symbol.to_lowercase()))
}

/// The ticker whose company artwork a stock market is drawn with: an option's is its underlying's.
fn company_ticker(source: DataSource, ticker: &str) -> String {
    source
        .multiple_of(ticker)
        .unwrap_or_else(|| ticker.to_owned())
}

/// Company artwork for equities of any stock source, keyed by uppercase exchange ticker: the first
/// of two public sets that has one. The answer says whether a set could not be asked (or answered
/// with an error) and none had it, so that miss is retried soon rather than remembered for a day.
fn stock_icon(ticker: &str) -> (Option<String>, bool) {
    let ticker = ticker.trim().to_uppercase();
    if !is_stock_ticker(&ticker) {
        return (None, false);
    }
    first_found(
        [STOCK_CDN, STOCK_FALLBACK_CDN]
            .into_iter()
            .map(|cdn| probe(format!("{cdn}/{ticker}.png"))),
    )
}

/// The first artwork found, asking no further once there is one, and whether a probe failed on
/// the way (which matters only when none was found).
fn first_found(
    answers: impl IntoIterator<Item = Result<Option<String>, ()>>,
) -> (Option<String>, bool) {
    let mut failed = false;
    for answer in answers {
        match answer {
            Ok(Some(url)) => return (Some(url), false),
            Ok(None) => {}
            Err(()) => failed = true,
        }
    }
    (None, failed)
}

/// A stock ticker, as listed: letters and digits, with a share class after a `.` or `-` (`BRK.B`,
/// `BRK-B`). A listing outside the US (`yahoo_listing`) also has its exchange's suffix, after the
/// class or unit if it has one (`AP-UN.TO`). Stricter than `is_plausible_symbol`, which would
/// refuse the class.
fn is_stock_ticker(ticker: &str) -> bool {
    let parts = || ticker.split(['.', '-']);
    let words =
        parts().all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()));
    words
        && (parts().count() <= 2 || yahoo_listing::find(ticker).is_some())
        && ticker.len() <= MAX_SYMBOL_LENGTH
}

/// Whether `url` serves an image: the URL if so, nothing for an answer that says there is none
/// (404, or 410 for one taken down), an error for anything else (a 403 that refuses the request,
/// a 5xx, a rate limit, no connection), which says nothing about the ticker.
fn probe(url: String) -> Result<Option<String>, ()> {
    verdict(crate::service::net::http::head_status(&url).ok(), url)
}

fn verdict(status: Option<u16>, url: String) -> Result<Option<String>, ()> {
    match status {
        Some(200) => Ok(Some(url)),
        Some(404 | 410) => Ok(None),
        _ => Err(()),
    }
}

fn verified(url: String) -> Option<String> {
    (crate::service::net::http::head_status(&url).ok()? == 200).then_some(url)
}

// MARK: Source-specific

/// A coin's artwork by CoinGecko id, for ids outside the snapshot.
fn coingecko_icon_by_id(id: &str) -> Result<Option<String>, ()> {
    coin_directory()?.artwork_of(id).map_err(|_| ())
}

struct DexPairIcon {
    image: Option<String>,
    base_symbol: Option<String>,
}

/// DEXScreener's own artwork for a pair, and the real ticker behind its address.
fn dex_pair_icon(address: &str) -> Result<Option<DexPairIcon>, ()> {
    let query = address.trim();
    if query.is_empty() {
        return Ok(None);
    }
    let url = format!("{DEXSCREENER}/search?q={query}");
    let body =
        crate::service::net::http::get_text(&url, &[], crate::service::net::http::Retry::Transient)
            .map_err(|_| ())?;
    Ok(parse_dex_pair(&body))
}

fn parse_dex_pair(body: &str) -> Option<DexPairIcon> {
    let value: Value = serde_json::from_str(body).ok()?;
    let pairs = value.get("pairs")?.as_array()?;
    let first = pairs.first()?;
    Some(DexPairIcon {
        image: pairs
            .iter()
            .find_map(|pair| pair.pointer("/info/imageUrl").and_then(Value::as_str))
            .map(str::to_owned),
        base_symbol: first
            .pointer("/baseToken/symbol")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_stored_before_perpetuals_asked_their_listing_is_not_read_again() {
        let old = |source: DataSource, ticker: &str| {
            format!("{}:{}", source.watchlist_slug(), ticker.to_lowercase())
        };
        let perpetual = "CATUSDT.P";
        assert_ne!(
            key(DataSource::Binance, perpetual),
            old(DataSource::Binance, perpetual)
        );
        assert_eq!(
            key(DataSource::Binance, "CATUSDT"),
            old(DataSource::Binance, "CATUSDT")
        );
    }

    #[test]
    fn an_option_is_drawn_with_the_artwork_of_what_it_is_on() {
        let of = |ticker| company_ticker(DataSource::Yahoo, ticker);
        assert_eq!(of("AAPL261218C00200000"), "AAPL");
        assert_eq!(of("BRK-B"), "BRK-B");
    }

    use crate::service::cache::disk::DiskCache;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    const DAY_MS: i64 = 86_400_000;

    /// A lookup cache in memory with a clock the test moves.
    fn store() -> (LookupCache, Arc<AtomicI64>) {
        let disk: &'static DiskCache = Box::leak(Box::new(DiskCache::disabled()));
        let clock = Arc::new(AtomicI64::new(1_000 * DAY_MS));
        let reader = Arc::clone(&clock);
        let store = LookupCache::for_tests(disk, Box::new(move || reader.load(Ordering::Relaxed)));
        (store, clock)
    }

    fn seeded(store: &LookupCache) -> Entry {
        let mut entry = Entry::default();
        entry.seed(
            "binance:btcusdt",
            store.get(URL_NAMESPACE, "binance:btcusdt", URL_TTL),
        );
        entry
    }

    #[test]
    fn a_stored_artwork_is_known_on_the_first_look() {
        let (store, clock) = store();
        store.put(URL_NAMESPACE, "binance:btcusdt", &Some("https://x/btc.png"));
        let entry = seeded(&store);
        assert_eq!(
            entry.url().as_deref().map(String::as_str),
            Some("https://x/btc.png")
        );
        assert!(!entry.revalidate);

        // Past `URL_TTL` it still shows, and is looked up again behind it.
        clock.fetch_add(31 * DAY_MS, Ordering::Relaxed);
        let entry = seeded(&store);
        assert_eq!(
            entry.url().as_deref().map(String::as_str),
            Some("https://x/btc.png")
        );
        assert!(entry.revalidate);
    }

    #[test]
    fn a_stored_miss_holds_for_a_day_then_the_chain_runs_again() {
        let (store, clock) = store();
        store.put(URL_NAMESPACE, "binance:btcusdt", &None::<String>);
        clock.fetch_add(DAY_MS / 2, Ordering::Relaxed);
        let entry = seeded(&store);
        assert!(entry.url.is_none());
        assert!(
            entry
                .retry_after
                .is_some_and(|after| after > Instant::now())
        );

        clock.fetch_add(DAY_MS, Ordering::Relaxed);
        let entry = seeded(&store);
        assert!(entry.url.is_none() && entry.retry_after.is_none());
    }

    #[test]
    fn nothing_stored_leaves_the_entry_to_be_resolved() {
        let (store, _) = store();
        let entry = seeded(&store);
        assert!(entry.url.is_none() && entry.retry_after.is_none() && !entry.revalidate);
    }

    fn resolve_test(store: &LookupCache, key: &str, found: Option<String>, failed: bool) -> Entry {
        let cache = Mutex::default();
        let (_, token) = begin(&cache, store, key);
        load(&cache, store, key, &token.unwrap(), || (found, failed));
        cache.into_inner().unwrap().remove(key).unwrap()
    }

    #[test]
    fn a_found_artwork_is_stored_and_a_clean_miss_too_but_a_failure_is_not() {
        let (store, _) = store();
        let url = "https://x/a.png";
        let found = resolve_test(&store, "k:found", Some(url.into()), false);
        assert_eq!(found.url().as_deref().map(String::as_str), Some(url));
        assert_eq!(
            store
                .get::<Option<String>>(URL_NAMESPACE, "k:found", URL_TTL)
                .unwrap()
                .value
                .as_deref(),
            Some(url)
        );
        let missed = resolve_test(&store, "k:missed", None, false);
        assert!(missed.waiting());
        assert!(
            store
                .get::<Option<String>>(URL_NAMESPACE, "k:missed", URL_TTL)
                .unwrap()
                .value
                .is_none()
        );
        let failed = resolve_test(&store, "k:failed", None, true);
        assert!(failed.waiting());
        assert!(
            store
                .get::<Option<String>>(URL_NAMESPACE, "k:failed", URL_TTL)
                .is_none()
        );
    }

    #[test]
    fn re_resolving_a_stored_artwork_that_now_finds_nothing_keeps_showing_it() {
        let (store, clock) = store();
        let old = "https://x/old.png";
        store.put(URL_NAMESPACE, "k:old", &Some(old));
        clock.fetch_add(31 * DAY_MS, Ordering::Relaxed);
        let cache = Mutex::default();
        let (url, token) = begin(&cache, &store, "k:old");
        assert_eq!(url.as_deref().map(String::as_str), Some(old));
        load(&cache, &store, "k:old", &token.unwrap(), || (None, false));
        let (url, token) = begin(&cache, &store, "k:old");
        assert_eq!(url.as_deref().map(String::as_str), Some(old));
        assert!(token.is_none());
        assert_eq!(
            store
                .get::<String>(URL_NAMESPACE, "k:old", URL_TTL)
                .unwrap()
                .value,
            old
        );
        let updated = resolve_test(&store, "k:old", Some("https://x/new.png".into()), false);
        assert_eq!(
            updated.url().as_deref().map(String::as_str),
            Some("https://x/new.png")
        );
    }

    #[test]
    fn the_first_look_does_not_resolve_what_is_already_stored() {
        let (store, _) = store();
        let cache = Mutex::default();
        store.put(URL_NAMESPACE, "key", &Some("https://x/p.png"));
        let (url, token) = begin(&cache, &store, "key");
        assert_eq!(url.as_deref().map(String::as_str), Some("https://x/p.png"));
        assert!(token.is_none());
    }

    #[test]
    fn a_cold_frame_uses_the_stored_answer_on_the_worker_and_clearing_retires_the_job() {
        let (store, _) = store();
        let cache = Mutex::default();
        let (_, token) = begin(&cache, &store, "key");
        let (wake, count) = crate::service::notify::counting::counter();
        let mut display = display::Window::default();
        display.begin(wake);
        assert!(begin(&cache, &store, "key").1.is_none(), "only one worker");
        display.end();
        let token = token.unwrap();
        store.put(URL_NAMESPACE, "key", &Some("https://x/a.png"));
        load(&cache, &store, "key", &token, || {
            panic!("unnecessary lookup")
        });
        token.wake();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(
            begin(&cache, &store, "key")
                .0
                .as_deref()
                .map(String::as_str),
            Some("https://x/a.png")
        );
        let (_, token) = begin(&cache, &store, "other");
        load(&cache, &store, "other", &token.unwrap(), || {
            lock(&cache).clear();
            assert!(begin(&cache, &store, "other").1.is_some());
            (Some("old".into()), false)
        });
        assert!(store.get_value(URL_NAMESPACE, "other", URL_TTL).is_none());
        let entry = &lock(&cache)["other"];
        assert!(entry.resolving.is_some() && entry.url().is_none());
    }

    #[test]
    fn a_failed_coin_lookup_is_never_promoted_to_a_persistent_miss() {
        let cache = Lookups::default();
        assert_eq!(search_once(&cache, "test", || (None, true)), (None, true));
        assert_eq!(
            search_once(&cache, "test", || panic!("retried early")),
            (None, true)
        );
        assert_eq!(
            search_once(&cache, "ok", || (Some("url".into()), false)),
            (Some("url".into()), false)
        );
        assert_eq!(
            search_once(&cache, "ok", || panic!("not shared")),
            (Some("url".into()), false)
        );
        search_once(&cache, "old", || {
            lock(&cache).clear();
            (Some("old".into()), false)
        });
        assert!(lock(&cache).is_empty());
    }

    #[test]
    fn artwork_once_stored_for_a_grain_is_no_longer_shown() {
        for (market, shown) in [("CORN_USD", false), ("BTC_USD", true)] {
            let key = key(DataSource::Oanda, market);
            let mut entry = Entry::default();
            let _pin = entry.set_url(&key, "https://x/coin.png".into());
            let held = Mutex::new(HashMap::from([(key.clone(), entry)]));
            let (store, _) = store();
            assert_eq!(
                cached(DataSource::Oanda, market, &held, &store).0.is_some(),
                shown,
                "{market}"
            );
        }
    }

    #[test]
    fn clearing_memory_forgets_what_was_resolved() {
        let key = key(DataSource::Binance, "CLEARTESTUSDT");
        lock(cache()).insert(key.clone(), Entry::default());
        clear_memory();
        assert!(!lock(cache()).contains_key(&key));
    }

    #[test]
    fn binance_base_drops_any_known_quote() {
        for (symbol, base) in [
            ("BTCUSDT", "btc"),
            ("XRPBTC", "xrp"),
            ("SOLBNB", "sol"),
            ("ETHFDUSD", "eth"),
            ("SEIUSDT", "sei"),
        ] {
            assert_eq!(base_symbol(DataSource::Binance, symbol), base);
        }
        assert_eq!(base_symbol(DataSource::Coinbase, "SEI-USD"), "sei");
        assert_eq!(base_symbol(DataSource::Okx, "SEI-USDT"), "sei");
        assert_eq!(base_symbol(DataSource::Kraken, "SEI/USD"), "sei");
        assert_eq!(base_symbol(DataSource::Bybit, "SEIUSDT"), "sei");
        assert_eq!(base_symbol(DataSource::Gate, "SEI_USDT"), "sei");
        assert_eq!(base_symbol(DataSource::Mexc, "SEIUSDT"), "sei");
    }

    #[test]
    fn a_dex_pair_gives_its_artwork_and_the_real_ticker() {
        let body = r#"{"pairs":[
            {"baseToken":{"symbol":"MCADE"},"info":null},
            {"baseToken":{"symbol":"MCADE"},"info":{"imageUrl":"https://x/mcade.png"}}
        ]}"#;
        let pair = parse_dex_pair(body).expect("pair");
        assert_eq!(pair.image.as_deref(), Some("https://x/mcade.png"));
        assert_eq!(pair.base_symbol.as_deref(), Some("MCADE"));
        assert!(parse_dex_pair(r#"{"pairs":[]}"#).is_none());
        assert!(parse_dex_pair(r#"{"pairs":null}"#).is_none());
    }

    #[test]
    fn only_ticker_shaped_strings_are_searched() {
        assert!(is_plausible_symbol("sei"));
        assert!(is_plausible_symbol("mcade"));
        assert!(!is_plausible_symbol(""));
        assert!(!is_plausible_symbol("5zpyutju9ee6jfymdgok"));
        assert!(!is_plausible_symbol("so-l"));
    }

    #[test]
    fn a_share_class_is_a_stock_ticker_and_odd_text_is_not() {
        for ticker in ["AAPL", "BRK.B", "BRK-B", "CRWV", "BF.A"] {
            assert!(is_stock_ticker(ticker), "{ticker}");
        }
        for ticker in [
            "",
            ".B",
            "BRK.",
            "BRK.B.C",
            "BRK B",
            "BRK/B",
            "../x",
            "AAAAAAAAAAAAA",
        ] {
            assert!(!is_stock_ticker(ticker), "{ticker}");
        }
    }

    #[test]
    fn a_listing_abroad_keeps_its_class_or_unit_and_its_suffix() {
        for ticker in [
            "RY.TO",
            "BBD-B.TO",
            "AP-UN.TO",
            "ENB-PF-A.TO",
            "DLR-U.TO",
            "DEF.V",
            "DCAM.PA",
            "3USL.MI",
        ] {
            assert!(is_stock_ticker(ticker), "{ticker}");
        }
        // Only a supported suffix makes room for a second separator.
        for ticker in ["AP-UN.XX", "AP-UN-A", ".TO", "-UN.TO", "AP-.TO", "A/B-C.TO"] {
            assert!(!is_stock_ticker(ticker), "{ticker}");
        }
    }

    #[test]
    fn a_miss_is_final_only_when_no_set_failed() {
        let url = || Some("https://example.test/ANT.png".to_owned());
        assert_eq!(first_found([Ok(None), Ok(None)]), (None, false));
        // A set that could not answer, with the other saying none: retried soon, not cached.
        assert_eq!(first_found([Err(()), Ok(None)]), (None, true));
        assert_eq!(first_found([Ok(None), Err(())]), (None, true));
        // Any set having it is the answer, whatever the other did.
        assert_eq!(first_found([Err(()), Ok(url())]), (url(), false));
        let mut asked = 0;
        let found = first_found(std::iter::from_fn(|| {
            asked += 1;
            Some(Ok(url()))
        }));
        assert_eq!(found, (url(), false));
        assert_eq!(
            asked, 1,
            "the second set is not asked once the first has it"
        );
    }

    #[test]
    fn only_a_404_or_410_says_there_is_no_artwork() {
        let url = || "https://example.test/ANT.png".to_owned();
        assert_eq!(verdict(Some(200), url()), Ok(Some(url())));
        assert_eq!(verdict(Some(404), url()), Ok(None));
        assert_eq!(verdict(Some(410), url()), Ok(None));
        // A refusal, a server fault, a rate limit and no answer at all say nothing of the ticker.
        for status in [Some(403), Some(429), Some(500), Some(503), None] {
            assert_eq!(verdict(status, url()), Err(()), "{status:?}");
        }
    }

    #[test]
    fn in_memory_icon_cache_is_bounded_without_evicting_inflight_entries() {
        let mut map = HashMap::new();
        map.insert(
            "inflight".to_owned(),
            Entry {
                resolving: Some(Arc::new(display::requested())),
                ..Entry::default()
            },
        );
        for index in 0..(MAX_CACHE_ENTRIES + 10) {
            ensure_entry(&mut map, format!("sym:{index}"));
        }
        assert_eq!(map.len(), MAX_CACHE_ENTRIES);
        assert!(map.contains_key("inflight"));
    }
}
