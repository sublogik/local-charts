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
use local_charts_market_core::market::bucket::{FoldPlan, Grid};
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::time::Duration;

const PAGING: Paging = Paging {
    // A page of the shortest bars is five sessions: one request, a second or less on this computer.
    page: 2_000,
    // Some 130 sessions of minutes, or every day there is.
    max_candles: 50_000,
    pause: Duration::ZERO,
    history_start: HistoryStart::ShortPage,
};

struct Session<'a, const CONTINUOUS: bool> {
    venue: &'a Ibkr,
    hours: SessionMode,
}

impl<const CONTINUOUS: bool> KlineEndpoint for Session<'_, CONTINUOUS> {
    const SOURCE: DataSource = DataSource::Ibkr;
    // IBKR only accepts a window ending now on CONTFUT. Fetch that
    // window once, rather than re-reading it for each earlier page.
    const PAGING: Paging = if CONTINUOUS {
        Paging {
            page: PAGING.max_candles,
            ..PAGING
        }
    } else {
        PAGING
    };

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
        let listing = local_charts_market_core::market::ibkr_listing::parse(id);
        let foreign = listing.is_some();
        let extended_rth_off = listing.is_some_and(|l| l.uses_extended_rth_off());
        let hours = if foreign {
            if extended_rth_off {
                SessionMode::Extended
            } else {
                SessionMode::Regular
            }
        } else {
            self.hours
        };
        // A live request is sliced by count before it reaches the session filter.
        // SMART trades an extra seven hours each day, including immediately before
        // 04:00. Reach past that night even on a one-bar refresh.
        let count = if !foreign && hours == SessionMode::Extended && before.is_none() {
            let per_hour = (3_600_000 / base.nominal_ms()) as usize;
            limit + 7 * per_hour * limit.div_ceil(16 * per_hour)
        } else {
            limit
        };
        let request = BarsRequest {
            feed: if extended_rth_off {
                BarFeed::Extended
            } else if hours.is_regular() {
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
    let open_time = bar.stamp.open_ms(grid)?;
    let close_time = if matches!(bar.stamp, Stamp::Day(_))
        && (grid.is_forex_day() || matches!(grid, Grid::Zoned(_)))
    {
        grid.next_bucket_start_ms(length, open_time)
            .checked_sub(1)?
    } else {
        open_time.checked_add(length.nominal_ms() - 1)?
    };
    [bar.open, bar.high, bar.low, bar.close]
        .iter()
        .all(|price| price.is_finite())
        .then_some(Kline {
            open_time,
            close_time,
            open: bar.open,
            high: bar.high,
            low: bar.low,
            close: bar.close,
            volume: bar
                .volume
                .filter(|volume| volume.is_finite() && *volume >= 0.0)
                .unwrap_or(f64::NAN),
        })
}

impl CandleSource for Ibkr {
    fn fetch_candles(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
        let symbol = request.symbol.clone().for_timeframe(request.timeframe);
        let hours = symbol.session();
        let now = self.clock.now_ms();
        let request = CandleRequest {
            symbol: &symbol,
            ..*request
        };
        if DataSource::Ibkr.is_continuous_future(symbol.as_str()) {
            kline_endpoint::candles(&Session::<true> { venue: self, hours }, now, &request)
        } else {
            kline_endpoint::candles(&Session::<false> { venue: self, hours }, now, &request)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::fakes::Rig;
    use local_charts_market_core::calendar::days_from_civil;
    use local_charts_market_core::market::session::is_trading_day;
    use local_charts_market_core::screener::{Cap, Comparison, Metric, Metrics, Preset, Rule};

    fn daily_bar(day: i64, price: f64, volume: Option<f64>) -> Bar {
        Bar {
            stamp: Stamp::Day(day),
            open: price,
            high: price + 1.0,
            low: price - 1.0,
            close: price,
            volume,
        }
    }

    #[test]
    fn a_globex_daily_candle_starts_in_the_same_bucket_as_sunday_evening() {
        let monday = days_from_civil(2026, 12, 28);
        let candle = kline(
            daily_bar(monday, 7000., Some(19.)),
            Timeframe::DAY_1,
            Grid::Globex,
        )
        .unwrap();
        let sunday_night = monday * 86_400_000 - 30 * 60_000;
        assert_eq!(
            candle.open_time,
            Grid::Globex.bucket_start_ms(Timeframe::DAY_1, sunday_night)
        );
        assert_eq!(Grid::Globex.trading_day(candle.open_time), monday);
        assert_eq!(
            candle.close_time + 1,
            Grid::Globex.next_bucket_start_ms(Timeframe::DAY_1, sunday_night)
        );
    }

    #[test]
    fn missing_or_negative_volume_stays_unknown_while_documented_zero_stays_zero() {
        let last = days_from_civil(2026, 3, 31);
        let days: Vec<i64> = (last - 40..=last)
            .filter(|&day| is_trading_day(day))
            .collect();
        let preset = Preset::Liquid;
        let mut filters = preset.defaults();
        assert!(filters.set(
            preset,
            Metric::Volume,
            Some(Rule {
                comparison: Comparison::AtMost,
                value: 100.0,
                ..Metric::Volume.suggested(preset)
            }),
        ));
        assert!(filters.set(preset, Metric::Turnover, None));

        for unknown in [None, Some(-1.0), Some(f64::NAN), Some(f64::INFINITY)] {
            let rig = Rig::new();
            let mut raw: Vec<Bar> = days
                .iter()
                .map(|&day| daily_bar(day, 20.0, Some(500.0)))
                .collect();
            raw.last_mut().unwrap().volume = unknown;
            rig.gateway.answer_bars(raw);
            let candles = Ibkr::new(&rig.context())
                .fetch_candles(&CandleRequest::latest(
                    &VenueSymbol::new(DataSource::Ibkr, "AAPL"),
                    Timeframe::DAY_1,
                    days.len(),
                ))
                .unwrap();
            assert!(
                candles.last().unwrap().volume.is_nan(),
                "unknown volume {unknown:?} must stay NaN"
            );
            assert!(
                Metrics::for_screen(&candles, preset, &filters).is_none(),
                "unknown volume {unknown:?} must not pass volume <= 100"
            );
        }

        // Genuine documented zero volume stays 0.0 and passes volume <= 100.
        let rig = Rig::new();
        let mut raw: Vec<Bar> = days
            .iter()
            .map(|&day| daily_bar(day, 20.0, Some(500.0)))
            .collect();
        raw.last_mut().unwrap().volume = Some(0.0);
        rig.gateway.answer_bars(raw);
        let candles = Ibkr::new(&rig.context())
            .fetch_candles(&CandleRequest::latest(
                &VenueSymbol::new(DataSource::Ibkr, "AAPL"),
                Timeframe::DAY_1,
                days.len(),
            ))
            .unwrap();
        assert_eq!(candles.last().unwrap().volume, 0.0);
        let metrics = Metrics::for_screen(&candles, preset, &filters).unwrap();
        assert!(filters.matches(preset, &metrics, Cap::Millions(500.0)));
    }
}
