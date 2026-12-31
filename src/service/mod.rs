pub mod alert;
pub mod alpaca_sign_in;
pub mod annotation;
pub mod archive;
pub mod benchmarks;
pub mod cache;
pub mod calendar;
pub(crate) mod chart_series;
pub mod custom;
pub mod depth;
pub mod diagnostics;
pub mod discovery;
pub mod doji;
pub mod dxfeed;
pub mod editor_theme;
pub mod equity_access;
pub mod flex;
pub mod fundamentals;
pub mod fx;
pub mod ibkr;
pub mod image;
pub mod keychain;
pub mod liquidation;
pub mod live;
pub mod llm;
pub mod ma_alerts;
pub mod metatrader;
pub mod net;
pub mod news;
pub mod notify;
pub mod portfolio;
pub mod provider_message;
pub mod rate_wait;
pub mod screener;
pub(crate) mod served;
pub mod snapshot;
pub mod sound;
pub mod stream;
pub mod system;
pub mod taker_flow;
pub mod tls_identity;
pub mod tradingview;
pub mod update;
pub mod watchlist_quotes;
pub mod webhook;
pub(in crate::service) mod wiring;
pub mod work_queue;

#[cfg(test)]
pub(crate) use wiring::gateway::TwsGateway;
#[cfg(test)]
pub(crate) use wiring::gateway::chart_fixture;
#[cfg(test)]
pub(crate) use wiring::gateway::fake_tws;

use local_charts_market::candles::normalize;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::ports::credentials::AlpacaAuth;
use local_charts_market::venue::Venue;
use local_charts_market::venue::candles::{CandleRequest, Span};
use local_charts_market::venue::exchange::ExchangeVenue;
use local_charts_market::venue::options::OptionChain;
use local_charts_market::venue::search::{SearchResult, StockListing};
use local_charts_market_core::exchange::Exchange;
use local_charts_market_core::market::cmc::LatestReading;
use local_charts_market_core::market::formula;
use local_charts_market_core::market::oanda::OandaCredentials;
use local_charts_market_core::{DataSource, Kline, Listing, PmSeries, Timeframe, VenueSymbol};
use std::time::Duration;

/// The venue behind `source`.
pub fn for_source(source: DataSource) -> &'static dyn Venue {
    wiring::venues().venue(source)
}

/// [`CandleSource::request_reach`] of `source`; None too for a venue that serves the newest
/// candles only.
///
/// [`CandleSource::request_reach`]: local_charts_market::venue::candles::CandleSource::request_reach
pub fn request_reach(source: DataSource) -> Option<usize> {
    match for_source(source).candles() {
        local_charts_market::venue::candles::Candles::Ranged(candles) => candles.request_reach(),
        local_charts_market::venue::candles::Candles::Newest(_) => None,
    }
}

/// The venue of `exchange`, with its order book, liquidations and trades.
pub fn for_exchange(exchange: Exchange) -> &'static dyn ExchangeVenue {
    wiring::venues().exchange(exchange)
}

/// Every venue, in the order the pickers list them.
pub fn venues() -> impl Iterator<Item = &'static dyn Venue> {
    wiring::venues().all()
}

/// The listings whose forming candle a chart takes from a socket.
pub fn candle_stream_listings() -> impl Iterator<Item = Listing> {
    venues()
        .filter_map(Venue::candle_stream)
        .flat_map(|stream| stream.listings().iter().copied())
}

/// Whether candles older than the ones held can be had for `source` at `timeframe`, which
/// scrolling back past what a refresh brings needs: its venue serves older pages, and its history
/// goes on past one page of the candles it makes `timeframe` from.
pub fn pages_back(source: DataSource, timeframe: Timeframe) -> bool {
    for_source(source).candles().serves_ranges() && source.history_outlasts_a_page(timeframe)
}

/// Whether a chart of `listing` takes its forming candle from a socket: its venue streams candles
/// and follows that market.
pub fn streams_candles(listing: Listing) -> bool {
    for_source(listing.source)
        .candle_stream()
        .is_some_and(|stream| stream.listings().contains(&listing))
}

/// Whether `source`'s trades come from one connection shared by everything that wants them
/// (`live::trades`): a chart of one of its stocks extends its forming candle from them. A chart's
/// own candle stream, where it has one, wins.
pub fn streams_trades(source: DataSource) -> bool {
    for_source(source)
        .quote_stream()
        .is_some_and(|stream| stream.named_only())
}

/// Whether the host of `source`'s provider keeps a schedule of its own for requests (one every few
/// seconds), so its charts are asked for less often.
pub fn is_paced(source: DataSource) -> bool {
    for_source(source)
        .info()
        .pace
        .is_some_and(local_charts_market::ports::http::Pace::spaces_requests)
}

/// Settings ▸ Market Data ▸ Alpaca ▸ Test Connection, with the keys typed on the page.
pub fn alpaca_test_connection(key_id: &str, secret_key: &str) -> Result<(), ProviderError> {
    wiring::venues()
        .alpaca
        .test_connection(&AlpacaAuth::keys(key_id, secret_key))
}

/// Settings ▸ Market Data ▸ Alpaca ▸ Test Connection, with the token Alpaca's sign-in gave.
pub fn alpaca_test_sign_in(access_token: &str) -> Result<(), ProviderError> {
    wiring::venues()
        .alpaca
        .test_connection(&AlpacaAuth::token(access_token))
}

/// Settings ▸ Market Data ▸ Oanda ▸ Test Connection, with the login typed on the page.
pub fn oanda_test_connection(login: &OandaCredentials) -> Result<(), ProviderError> {
    wiring::venues().oanda.test_connection(login)
}

/// Settings ▸ Market Data ▸ CoinMarketCap ▸ Test Connection, with the key saved (or in the environment).
pub fn cmc_test_connection() -> Result<(), ProviderError> {
    wiring::venues().cmc.test_connection()
}

/// Settings ▸ Market Data ▸ Tiingo ▸ Test Connection, with the saved token.
pub fn bitpanda_test_connection() -> Result<(), ProviderError> {
    wiring::venues().bitpanda.test_connection()
}

/// Settings ▸ Market Data ▸ Interactive Brokers ▸ Test Connection: whether Trader Workstation or IB Gateway
/// answers where the saved connection says it listens.
pub fn ibkr_test_connection() -> Result<(), ProviderError> {
    let result = wiring::gateway()
        .test_tws()
        .map_err(local_charts_market::ibkr_error);
    if result.is_ok() {
        ibkr::note_connected();
    }
    result
}

/// Settings ▸ Market Data ▸ Interactive Brokers ▸ IBKR Desktop ▸ Test Connection: whether IBKR
/// Desktop answers with the saved port, token and certificate.
pub fn ibkr_desktop_test_connection() -> Result<(), ProviderError> {
    let result = wiring::gateway()
        .test_desktop()
        .map_err(local_charts_market::ibkr_error);
    if result.is_ok() {
        ibkr::note_connected();
    }
    result
}

/// Settings ▸ Market Data ▸ Twelve Data ▸ Test Connection, with the saved key.
pub fn twelvedata_test_connection() -> Result<(), ProviderError> {
    wiring::venues().twelvedata.test_connection()
}

pub fn tiingo_test_connection() -> Result<(), ProviderError> {
    wiring::venues().tiingo.test_connection()
}

/// Where the candles kept for good are stored: `candle-archive.sqlite` in the data directory.
pub fn candle_archive_path() -> Option<std::path::PathBuf> {
    Some(crate::paths::data_dir()?.join(wiring::archive::FILE_NAME))
}

/// The last reading fetched for a CoinMarketCap "Latest" chart, if any. Cheap enough to ask at
/// every frame: it reads what a fetch kept.
pub fn cmc_latest_reading(symbol: &str) -> Option<LatestReading> {
    wiring::venues().cmc.latest_reading(symbol)
}

/// CoinMarketCap's Fear & Greed Index now, with its daily history (oldest first) when asked for.
/// Blocks. Shares the venue's hour-long response cache with the chart.
pub fn cmc_fear_greed(with_history: bool) -> Result<LatestReading, ProviderError> {
    wiring::venues().cmc.fear_greed(with_history)
}

/// The names the venues that publish them call the assets they list, from their day-long market
/// lists. Blocks.
pub fn listed_asset_names(sources: &[DataSource]) -> std::sync::Arc<discovery::names::Listed> {
    discovery::names::listed(
        venues()
            .filter(|venue| sources.contains(&venue.info().id))
            .filter_map(Venue::asset_names)
            .flat_map(|names| names.fetch_asset_names()),
    )
}

/// The perpetuals each exchange lists as something other than a coin, from its day-long list of
/// perpetuals; an exchange whose list cannot be had is left out. Blocks.
pub fn traditional_perpetuals(
    sources: &[DataSource],
) -> std::sync::Arc<discovery::names::Traditional> {
    std::sync::Arc::new(
        venues()
            .filter(|venue| sources.contains(&venue.info().id))
            .filter_map(|venue| {
                let listed = venue.traditional()?.traditional_listings().ok()?;
                Some((venue.info().id, listed))
            })
            .collect(),
    )
}

/// The month every watchlist sidebar draws. One for the app, so tabs and windows showing the same
/// markets share their reads.
pub fn month_trends() -> &'static discovery::trend::TrendLoader {
    static MONTH: std::sync::LazyLock<discovery::trend::TrendLoader> =
        std::sync::LazyLock::new(|| {
            discovery::trend::TrendLoader::new(discovery::trend::MONTH_DAYS, glance_klines)
        });
    &MONTH
}

/// The candles `request` names from the provider behind its symbol's source, oldest first. A
/// source folds finer candles for a length it lacks and answers `ErrorKind::Unsupported` when it
/// cannot reach it, never a nearby one. A source whose API takes no time range
/// (`Candles::Newest`) answers `ErrorKind::NoTimeRange` to any span but the newest.
pub fn fetch_candles(request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
    read_candles(request, false).map(|(candles, _)| candles)
}

fn read_candles(
    request: &CandleRequest<'_>,
    reload: bool,
) -> Result<(Vec<Kline>, Duration), ProviderError> {
    let fresh = |candles| (candles, Duration::ZERO);
    #[cfg(test)]
    if let Some(result) = chart_fixture::intercept(request) {
        return result.map(fresh);
    }
    let source = request.symbol.source();
    let venue = for_source(source);
    // The user's own series are built whole from checked values, and may reach back before 1970,
    // which in a provider's answer is only ever a time left out.
    let fetch = |request: &CandleRequest<'_>| {
        #[cfg(test)]
        if let Some(result) = chart_fixture::roll_read(request) {
            return result;
        }
        let candles = venue.candles().fetch(request)?;
        Ok(if source.restates_history(request.symbol.as_str()) {
            candles
        } else {
            normalize(candles)
        })
    };
    let Span::Latest(limit) = request.span else {
        return fetch(request).map(fresh);
    };
    let symbol = request.symbol;
    let timeframe = request.timeframe;
    let tail = |limit: u32| fetch(&CandleRequest::latest(symbol, timeframe, limit as usize));
    // What may be rewritten is never held: a formula made with the user's data, as the data
    // itself. A continuous future is not either: the Gateway keeps its bars, and compares them. A
    // formula made with one is held, and compared as it is refreshed.
    let policy = cache::policy(symbol.listing(), timeframe).filter(|_| {
        !source.restates_history(symbol.as_str()) && !source.is_continuous_future(symbol.as_str())
    });
    match policy {
        Some(_) if reload => cache::reload(symbol, timeframe, limit as u32, tail),
        Some(policy) => cache::fetch(symbol, timeframe, limit as u32, policy, tail),
        None => tail(limit as u32).map(fresh),
    }
}

/// Whether this market offers dividend-adjusted daily history. No connection or login
/// check is made here. A supported provider can still refuse the actual request.
pub fn supports_dividend_adjusted_daily(symbol: &VenueSymbol) -> bool {
    local_charts_market::venue::candles::supports_dividend_adjusted_daily(symbol)
}

/// Fetch the venue's current split- and dividend-adjusted US daily prices, oldest first.
/// A range selects trading dates, not the vintage of the adjustments. Historical simulation
/// needs its own as-of normalization. Never merge a split-only live tail into these rows.
pub fn fetch_dividend_adjusted_daily(
    request: &CandleRequest<'_>,
) -> Result<Vec<Kline>, ProviderError> {
    use local_charts_market::venue::candles::Candles;
    let original = request.symbol;
    if request.timeframe != Timeframe::DAY_1 || !supports_dividend_adjusted_daily(original) {
        return Err(ProviderError::unsupported(
            original.listing(),
            request.timeframe,
        ));
    }
    // Adjusted prices are the regular session's, whatever days the market named holds.
    let symbol = original
        .clone()
        .in_session(local_charts_market_core::market::session::SessionMode::Regular);
    let request = CandleRequest {
        symbol: &symbol,
        ..*request
    };
    let Candles::Ranged(venue) = for_source(symbol.source()).candles() else {
        return Err(ProviderError::unsupported(
            symbol.listing(),
            request.timeframe,
        ));
    };
    if symbol.source() == DataSource::Ibkr {
        // This cache is scoped to the active connection. The Gateway checks the endpoint
        // even on hits and coalesces requests for overlapping blank-ended windows.
        return venue.fetch_dividend_adjusted_daily(&request);
    }
    cache::fetch_adjusted_daily(&request, || venue.fetch_dividend_adjusted_daily(&request))
}

/// The newest `limit` candles of the market `symbol` names on `source`: [`fetch_candles`] for a
/// caller that holds the market as text.
pub fn fetch_klines(
    source: DataSource,
    symbol: &str,
    timeframe: Timeframe,
    limit: u32,
) -> Result<Vec<Kline>, ProviderError> {
    fetch_candles(&CandleRequest::latest(
        &VenueSymbol::new(source, symbol),
        timeframe,
        limit as usize,
    ))
}

/// [`fetch_klines`] for a caller that shows a failure and cannot show that candles are old
/// ([`fetch_current_candles`]).
pub fn fetch_current(
    source: DataSource,
    symbol: &str,
    timeframe: Timeframe,
    limit: u32,
) -> Result<Vec<Kline>, ProviderError> {
    fetch_current_candles(&CandleRequest::latest(
        &VenueSymbol::new(source, symbol),
        timeframe,
        limit as usize,
    ))
}

/// [`fetch_candles`], where candles that the provider holds and could not renew are a failure.
pub(crate) fn fetch_current_candles(
    request: &CandleRequest<'_>,
) -> Result<Vec<Kline>, ProviderError> {
    let (answer, served) = served::collect(|| fetch_candles(request));
    if served.stale {
        answer.and(Err(ProviderError::interrupted(request.symbol.source())))
    } else {
        answer
    }
}

/// The newest candles of a market for a glance (a watchlist row's sparkline, the symbol picker's
/// preview, the new tab's trends): what a venue that keeps its downloads has kept, without asking
/// it, so resting on a market never spends a rationed plan (Tiingo's); Interactive Brokers uses a
/// bounded one-shot range so previews never open `keepUpToDate` live streams; any other venue's as
/// [`fetch_klines`] answers.
pub fn glance_klines(
    source: DataSource,
    symbol: &str,
    timeframe: Timeframe,
    limit: u32,
) -> Result<Vec<Kline>, ProviderError> {
    if source == DataSource::Ibkr {
        let market = VenueSymbol::new(source, symbol);
        let request =
            ibkr_glance_request(&market, timeframe, limit as usize, crate::clock::now_ms());
        return fetch_candles(&request);
    }
    let Some(kept) = for_source(source).kept() else {
        return fetch_klines(source, symbol, timeframe, limit);
    };
    kept.kept_candles(&CandleRequest::latest(
        &VenueSymbol::new(source, symbol),
        timeframe,
        limit as usize,
    ))
    .map(normalize)
}

fn ibkr_glance_request<'a>(
    market: &'a VenueSymbol,
    timeframe: Timeframe,
    limit: usize,
    now_ms: i64,
) -> CandleRequest<'a> {
    CandleRequest::between(market, timeframe, 0, now_ms.saturating_add(1), limit)
}

/// Whether a glance may ask for this market's price (`QuoteSource::glances`).
pub fn glances_quote(source: DataSource, symbol: &str) -> bool {
    for_source(source)
        .quotes()
        .is_none_or(|quotes| quotes.glances(symbol))
}

/// A chart's candles and, for a streamed source that folds its candles, the base candles the
/// newest of them is made of.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveCandles {
    pub candles: Vec<Kline>,
    /// The base candles of the newest candle's bucket, which a live feed's klines of the same
    /// length merge with bar by bar. Empty when the candles are native, the source has no feed or
    /// the request for them failed.
    pub bars: Vec<Kline>,
    /// How long before this answer the provider gave the candles: zero unless they were held.
    pub age: Duration,
    /// They are what was held, because the provider did not give newer ones.
    pub stale: bool,
}

impl From<Vec<Kline>> for LiveCandles {
    fn from(candles: Vec<Kline>) -> Self {
        Self {
            candles,
            bars: Vec::new(),
            age: Duration::ZERO,
            stale: false,
        }
    }
}

/// [`fetch_candles`]' newest `limit` for a chart, and for a source that streams its candles and folds `timeframe` from finer
/// ones, one more small request for those candles of the newest bucket (one bucket's
/// worth, after the folded answer). A failed second request leaves `bars` empty: the candles are
/// still good.
pub fn fetch_klines_live(
    symbol: &VenueSymbol,
    timeframe: Timeframe,
    limit: u32,
) -> Result<LiveCandles, ProviderError> {
    fetch_klines_since(symbol, timeframe, limit, None)
}

pub(crate) fn fetch_klines_since(
    symbol: &VenueSymbol,
    timeframe: Timeframe,
    limit: u32,
    reload: Option<chart_series::Reload>,
) -> Result<LiveCandles, ProviderError> {
    chart_series::fetch(symbol, timeframe, limit, reload, || {
        read_klines(symbol, timeframe, limit, reload)
    })
}

/// [`fetch_klines_since`] that shares no answer with another reader of the last two seconds.
pub(crate) fn read_klines(
    symbol: &VenueSymbol,
    timeframe: Timeframe,
    limit: u32,
    reload: Option<chart_series::Reload>,
) -> Result<LiveCandles, ProviderError> {
    if let Some(chart_series::Reload::Manual(since)) = reload {
        let expire = |market: &VenueSymbol, length: Timeframe| {
            let base = market.plan(length).map_or(length, |plan| plan.base());
            #[cfg(test)]
            if chart_fixture::roll_expire(market.as_str(), base, since) {
                return;
            }
            wiring::gateway().expire_bars(market.as_str(), base, since);
        };
        if symbol.source() == DataSource::Ibkr {
            expire(symbol, timeframe);
        } else if symbol.source() == DataSource::Formula
            && let Ok(formula) = formula::parse(symbol.as_str(), DataSource::Yahoo)
        {
            // The id names every leg's provider. A leg can be asked for another length.
            let plan = formula::Plan::new(&formula, timeframe);
            for (index, leg) in formula.legs().iter().enumerate() {
                if leg.source == DataSource::Ibkr {
                    expire(&leg.venue_symbol(), plan.asked(index));
                }
            }
        }
    }
    let (answer, served) = served::collect(|| {
        read_candles(
            &CandleRequest::latest(symbol, timeframe, limit as usize),
            reload.is_some(),
        )
    });
    let (candles, held) = answer?;
    // A formula's are as old as its oldest leg's.
    let age = served.age.max(held);
    let stale = served.stale;
    let bars = symbol
        .plan(timeframe)
        .filter(|plan| {
            !plan.is_native()
                && streams_candles(symbol.listing())
                && symbol.source().streams_symbol(symbol.as_str())
        })
        .and_then(|plan| {
            let (base, _) = read_candles(
                &CandleRequest::latest(symbol, plan.base(), plan.per_target()),
                reload.is_some(),
            )
            .ok()?;
            Some(plan.newest_bucket(&base))
        })
        .unwrap_or_default();
    Ok(LiveCandles {
        candles,
        bars,
        age,
        stale,
    })
}

/// How many choices of an event are fetched at once.
const CHOICE_FETCH_PARALLELISM: usize = 6;

/// Price history for each of `choices`, in order. A choice that fails to load comes back empty:
/// the chart draws whatever arrived.
pub fn fetch_choices(
    source: DataSource,
    choices: &[PmSeries],
    timeframe: Timeframe,
    limit: u32,
) -> Vec<(String, Vec<Kline>)> {
    let mut histories = Vec::with_capacity(choices.len());
    for batch in choices.chunks(CHOICE_FETCH_PARALLELISM) {
        std::thread::scope(|scope| {
            let handles: Vec<_> = batch
                .iter()
                .map(|choice| {
                    scope.spawn(|| {
                        fetch_klines(source, &choice.token_id, timeframe, limit).unwrap_or_default()
                    })
                })
                .collect();
            for (choice, handle) in batch.iter().zip(handles) {
                histories.push((choice.token_id.clone(), handle.join().unwrap_or_default()));
            }
        });
    }
    histories
}

/// Search one provider: its hits best first, as many as it keeps. The venue lists its markets and
/// says what it looked for; which comes first is the app's to say (`discovery::rank`).
pub fn search(source: DataSource, query: &str) -> Result<Vec<SearchResult>, ProviderError> {
    let hits = discovery::rank::settle(for_source(source).search().search_tickers(query)?);
    discovery::names::remember_stock_companies(&hits);
    Ok(hits)
}

/// The markets `source` knows to match `query` without asking it, best first: what to list beside
/// the failure of a [`search`].
pub fn known_matches(source: DataSource, query: &str) -> Vec<SearchResult> {
    discovery::rank::settle(for_source(source).search().known_tickers(query))
}

/// What a stock source lists a stock as, company and exchange, for a chart's header. Alpaca's
/// reads the asset list searches use, so it may download it, as Twelve Data's and dxFeed's do; Yahoo's is a search and Vietcap's
/// and the Moscow Exchange's read the list their search uses. Never from a frame.
pub fn stock_listing(
    source: DataSource,
    ticker: &str,
) -> Result<Option<StockListing>, ProviderError> {
    match source {
        DataSource::Alpaca => wiring::venues().alpaca.stock_listing(ticker),
        DataSource::Schwab => wiring::venues().schwab.stock_listing(ticker),
        DataSource::Massive => wiring::venues().massive.stock_listing(ticker),
        DataSource::Yahoo => wiring::venues().yahoo.stock_listing(ticker),
        DataSource::Vci => wiring::venues().vci.stock_listing(ticker),
        DataSource::Moex => wiring::venues().moex.stock_listing(ticker),
        DataSource::TwelveData => wiring::venues().twelvedata.stock_listing(ticker),
        DataSource::DxFeed => wiring::venues().dxfeed.stock_listing(ticker),
        // No other source lists stocks: nothing is listed under its tickers.
        _ => Ok(None),
    }
}

/// `source`'s options on `underlying` that expire on `expiry` (a day since 1970-01-01), or on the
/// nearest date there is one. Never from a frame.
pub fn option_chain(
    source: DataSource,
    underlying: &str,
    expiry: Option<i64>,
) -> Result<OptionChain, ProviderError> {
    match for_source(source).option_chains() {
        Some(chains) => chains.fetch_option_chain(underlying, expiry),
        None => Err(ProviderError::new(source, ErrorKind::UnknownSymbol)),
    }
}

/// Whether a provider can say which markets are busiest right now (Kalshi cannot).
pub fn supports_trending(source: DataSource) -> bool {
    for_source(source).trending().is_some()
}

/// The provider's busiest markets, or an empty list when it cannot say.
pub fn trending(source: DataSource, limit: usize) -> Result<Vec<SearchResult>, ProviderError> {
    for_source(source)
        .trending()
        .map_or(Ok(Vec::new()), |venue| venue.fetch_trending(limit))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod glance_tests {
    use super::*;

    #[test]
    fn ibkr_glance_uses_one_shot_between_request_ending_after_now() {
        let market = VenueSymbol::new(DataSource::Ibkr, "AAPL");
        let now_ms = 1_797_435_090_000;
        let request = ibkr_glance_request(&market, Timeframe::DAY_1, 31, now_ms);
        assert_eq!(
            request.span,
            Span::Between {
                start_ms: 0,
                end_ms: now_ms + 1,
                max: 31,
            }
        );
    }
}
