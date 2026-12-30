//! A venue's candles: one call, for the newest ones or for a span of time.

use crate::error::{ErrorKind, ProviderError};
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};

/// Candles a refresh asks for when it only needs the end of a held series. Four is at least two
/// whole buckets of a folded interval, so the oldest (cut by the request) can be dropped. A venue
/// answers them in one request, whatever the interval it folds from (its tests hold it to that),
/// unless its history leaves out the forming candle: Robinhood reads finer rows beside it. A formula
/// that a roll can restate answers with more, to be compared with what is held.
pub const TAIL_LIMIT: u32 = 4;

/// Which candles of a market are asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Span {
    /// The newest `count`.
    Latest(usize),
    /// Those that open in `[start_ms, end_ms)`, the newest `max` of them if there are more: a
    /// page of history older than what is held starts at the beginning of time. `start_ms` is
    /// before 1970 where a chart is (an index's history begins in 1927), so a venue whose API takes
    /// no such time asks from 0.
    Between {
        start_ms: i64,
        end_ms: i64,
        max: usize,
    },
}

impl Span {
    /// The most candles the span holds.
    pub fn count(self) -> usize {
        match self {
            Self::Latest(count) => count,
            Self::Between { max, .. } => max,
        }
    }
}

/// What a venue is asked for: candles of `timeframe` of one market.
#[derive(Clone, Copy, Debug)]
pub struct CandleRequest<'a> {
    pub symbol: &'a VenueSymbol,
    pub timeframe: Timeframe,
    pub span: Span,
}

impl<'a> CandleRequest<'a> {
    /// The newest `count` candles.
    pub fn latest(symbol: &'a VenueSymbol, timeframe: Timeframe, count: usize) -> Self {
        Self {
            symbol,
            timeframe,
            span: Span::Latest(count),
        }
    }

    /// The newest `max` candles that open in `[start_ms, end_ms)`.
    pub fn between(
        symbol: &'a VenueSymbol,
        timeframe: Timeframe,
        start_ms: i64,
        end_ms: i64,
        max: usize,
    ) -> Self {
        Self {
            symbol,
            timeframe,
            span: Span::Between {
                start_ms,
                end_ms,
                max,
            },
        }
    }
}

/// Whether the venue has a separate split- and dividend-adjusted daily series for this
/// market. An eligible symbol may still have no usable history or no permission to read it.
pub fn supports_dividend_adjusted_daily(symbol: &VenueSymbol) -> bool {
    matches!(
        symbol.source(),
        DataSource::Ibkr | DataSource::Yahoo | DataSource::Alpaca
    ) && !symbol.as_str().is_empty()
        && symbol.source().is_us_stock(symbol.as_str())
}

/// The provider's *current* adjusted history. Historical bounds select rows, not a vintage of
/// the adjustment factors. Never fill a missing row with a quote or a split-only candle.
/// A US daily candle is labelled by the UTC midnight of its exchange trading date.
pub(crate) fn adjusted_daily(
    source: DataSource,
    request: &CandleRequest<'_>,
    read: impl FnOnce(&str, Span) -> Result<Vec<Kline>, ProviderError>,
) -> Result<Vec<Kline>, ProviderError> {
    if request.symbol.source() != source
        || request.timeframe != Timeframe::DAY_1
        || !supports_dividend_adjusted_daily(request.symbol)
    {
        return Err(ProviderError::unsupported(source, request.timeframe));
    }
    let span = request.span;
    if span.count() == 0
        || matches!(span, Span::Between { start_ms, end_ms, .. } if start_ms >= end_ms)
    {
        return Ok(Vec::new());
    }
    let mut rows = read(request.symbol.as_str(), span)?;
    let day = Timeframe::DAY_1.nominal_ms();
    let mut previous = None;
    for row in &mut rows {
        if previous.is_some_and(|prior| prior >= row.open_time)
            || row.open_time.rem_euclid(day) != 0
            || row.open_time.checked_add(day - 1) != Some(row.close_time)
            || ![row.open, row.high, row.low, row.close]
                .into_iter()
                .all(|price| price.is_finite() && price > 0.0)
            || row.high < row.open.max(row.close)
            || row.low > row.open.min(row.close)
        {
            return Err(ProviderError::malformed(
                source,
                "invalid adjusted daily bar",
            ));
        }
        previous = Some(row.open_time);
        if !row.volume.is_finite() || row.volume < 0.0 {
            row.volume = f64::NAN;
        }
    }
    if let Span::Between {
        start_ms, end_ms, ..
    } = span
    {
        rows.retain(|row| row.open_time >= start_ms && row.open_time < end_ms);
    } else if rows.is_empty() {
        return Err(ProviderError::new(source, ErrorKind::NoData));
    }
    rows.drain(..rows.len().saturating_sub(span.count()));
    Ok(rows)
}

/// A venue that serves any span: the newest candles, older pages and a time range.
pub trait CandleSource: Send + Sync {
    /// The candles `request` names, oldest first.
    fn fetch_candles(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError>;

    /// Regular-session daily OHLC with the venue's split and dividend adjustments applied
    /// exactly once. Fetching normal history is never a fallback for this request.
    fn fetch_dividend_adjusted_daily(
        &self,
        request: &CandleRequest<'_>,
    ) -> Result<Vec<Kline>, ProviderError> {
        Err(ProviderError::unsupported(
            request.symbol.listing(),
            request.timeframe,
        ))
    }

    /// The most candles of one of the venue's own lengths one request reaches back to, however
    /// many it asks for: `usize::MAX` where it pages to any count. None where that is not one
    /// number (the venue serves a window of its own). Whoever puts the answers of two requests
    /// together stays within it, so as never to hold what one request would not give.
    fn request_reach(&self) -> Option<usize> {
        None
    }
}

/// A venue that keeps the candles it downloads for good (`ports::archive`) and can answer from
/// them alone. A glance (a sparkline, the symbol picker's preview) asks this, so that resting on a
/// market never spends a rationed plan's requests: what is not kept yet is `ErrorKind::NoData`.
pub trait KeptCandles: Send + Sync {
    /// The kept candles `request` names, oldest first, without asking the provider.
    fn kept_candles(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError>;
}

/// A venue that serves the newest candles only (a price line it samples itself), so that it has
/// no time range to be asked for and takes none.
pub trait NewestCandles: Send + Sync {
    /// The newest `count` candles of `symbol`, oldest first.
    fn fetch_newest(
        &self,
        symbol: &VenueSymbol,
        timeframe: Timeframe,
        count: usize,
    ) -> Result<Vec<Kline>, ProviderError>;
}

/// How a venue serves candles. A venue that has no time range is never asked for one and nothing
/// pages back from it: that is read from which of the two it offers.
#[derive(Clone, Copy)]
pub enum Candles<'a> {
    /// Only the newest candles.
    Newest(&'a dyn NewestCandles),
    /// The newest, older pages and a time range.
    Ranged(&'a dyn CandleSource),
}

impl Candles<'_> {
    /// Whether a time range can be asked of the venue.
    pub fn serves_ranges(&self) -> bool {
        matches!(self, Self::Ranged(_))
    }

    /// The candles `request` names, oldest first; `ErrorKind::NoTimeRange` for a time range asked
    /// of a venue that serves the newest only.
    pub fn fetch(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
        match (self, request.span) {
            (Self::Ranged(source), _) => source.fetch_candles(request),
            (Self::Newest(source), Span::Latest(count)) => {
                source.fetch_newest(request.symbol, request.timeframe, count)
            }
            (Self::Newest(_), Span::Between { .. }) => Err(ProviderError::new(
                request.symbol.source(),
                ErrorKind::NoTimeRange,
            )),
        }
    }
}
