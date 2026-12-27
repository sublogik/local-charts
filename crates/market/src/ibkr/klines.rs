//! Interactive Brokers equities. US stocks can combine extended and overnight feeds.
//!
//! The program answers the bars that end at a moment, counted in trading time, and is asked for
//! more than are wanted so that a holiday cannot leave a page short of its count (`wire`): a page
//! that comes back short is the start of the share's history. A bar of minutes is stamped where it
//! opens. A daily bar carries the trading date, placed on the same grid as
//! the intraday candles of that contract.

use super::Ibkr;
use super::wire::{self, provider_error};
use crate::candles::{market_plan, normalize};
use crate::error::{ErrorKind, ProviderError};
use crate::kline_endpoint::{self, KlineEndpoint};
use crate::paging::{HistoryStart, Paging};
use crate::ports::gateway::{Bar, BarFeed, BarsRequest, Stamp};
use crate::venue::candles::{CandleRequest, CandleSource};
use degenview_market_core::market::bucket::{FoldPlan, Grid};
use degenview_market_core::market::session::SessionMode;
use degenview_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::time::Duration;

const DAY_MS: i64 = 86_400_000;

const PAGING: Paging = Paging {
    // A page of the shortest bars is five sessions: one request, a second or less on this computer.
    page: 2_000,
    // Some 130 sessions of minutes, or every day there is.
    max_candles: 50_000,
    pause: Duration::ZERO,
    history_start: HistoryStart::ShortPage,
};

struct Session<'a> {
    venue: &'a Ibkr,
    hours: SessionMode,
}

impl KlineEndpoint for Session<'_> {
    const SOURCE: DataSource = DataSource::Ibkr;
    const PAGING: Paging = PAGING;

    fn fold_plan(
        &self,
        symbol: &VenueSymbol,
        timeframe: Timeframe,
    ) -> Result<FoldPlan, ProviderError> {
        market_plan(symbol, timeframe)
    }

    fn page(
        &self,
        id: &str,
        base: Timeframe,
        limit: usize,
        before: Option<i64>,
    ) -> Result<Vec<Kline>, ProviderError> {
        let ticker = wire::ticker(id);
        let listing = degenview_market_core::market::ibkr_listing::parse(id);
        let foreign = listing.is_some();
        let hours = if foreign {
            SessionMode::Regular
        } else {
            self.hours
        };
        // A live request is sliced by count before it reaches the session filter.
        // SMART trades an extra seven hours each day, including immediately before
        // 04:00. Reach past that night even on a one-bar refresh.
        let count = if hours == SessionMode::Extended && before.is_none() {
            let per_hour = (3_600_000 / base.nominal_ms()) as usize;
            limit + 7 * per_hour * limit.div_ceil(16 * per_hour)
        } else {
            limit
        };
        let request = BarsRequest {
            feed: if hours.is_regular() {
                BarFeed::Regular
            } else {
                BarFeed::Extended
            },
            ticker: &ticker,
            length: base,
            before_ms: before,
            count,
        };
        let bars = match self.venue.gateway.bars(&request) {
            Ok(bars) => bars,
            // Nothing before what was held: the start of the history, not a failure.
            Err(error) if before.is_some() && is_no_data(&error) => return Ok(Vec::new()),
            Err(error) => return Err(provider_error(error)),
        };
        // The additional venue can include weekend trading as well as the 20:00 ET
        // gap in SMART. Keep only the chart's trading days. In overlapping history
        // the consolidated candle wins as a whole, including its volume.
        let night = if hours == SessionMode::Hours24 {
            match self.venue.gateway.bars(&BarsRequest {
                feed: BarFeed::Overnight,
                ..request
            }) {
                Ok(bars) => bars,
                Err(error) if is_no_data(&error) => Vec::new(),
                Err(error) => return Err(provider_error(error)),
            }
        } else {
            Vec::new()
        };
        let grid = listing.map_or_else(|| hours.grid(), |listing| listing.grid());
        let mut candles = normalize(
            night
                .into_iter()
                .chain(bars)
                .filter_map(|bar| kline(bar, base, grid))
                .filter(|candle| {
                    foreign || !base.is_intraday() || grid.is_trading(candle.open_time)
                })
                .collect(),
        );
        if let Some(before) = before {
            candles.retain(|candle| candle.open_time < before);
        }
        candles.drain(..candles.len().saturating_sub(limit));
        Ok(candles)
    }
}

fn is_no_data(error: &crate::ports::gateway::Error) -> bool {
    provider_error(error.clone()).kind == ErrorKind::NoData
}

/// A bar as a candle of `length`, or `None` for one with a price that is no number.
fn kline(bar: Bar, length: Timeframe, grid: Grid) -> Option<Kline> {
    let open_time = match bar.stamp {
        Stamp::Instant(ms) => ms,
        Stamp::Day(days) => {
            let date = days.checked_mul(DAY_MS)?;
            match grid {
                Grid::Zoned(zone) => zone.utc_ms(date),
                _ => date,
            }
        }
    };
    [bar.open, bar.high, bar.low, bar.close]
        .iter()
        .all(|price| price.is_finite())
        .then_some(Kline {
            open_time,
            close_time: open_time.checked_add(length.nominal_ms() - 1)?,
            open: bar.open,
            high: bar.high,
            low: bar.low,
            close: bar.close,
            volume: bar.volume.filter(|volume| *volume >= 0.0).unwrap_or(0.0),
        })
}

impl CandleSource for Ibkr {
    fn fetch_candles(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
        let symbol = request.symbol.clone().for_timeframe(request.timeframe);
        let endpoint = Session {
            venue: self,
            hours: symbol.session(),
        };
        kline_endpoint::candles(
            &endpoint,
            self.clock.now_ms(),
            &CandleRequest {
                symbol: &symbol,
                ..*request
            },
        )
    }
}
