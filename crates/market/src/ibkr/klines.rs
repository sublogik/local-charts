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
use crate::ports::gateway::{Bar, BarFeed, BarFeeds, BarsRequest, Stamp};
use crate::venue::candles::{CandleRequest, CandleSource, Span, adjusted_daily};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::bucket::{FoldPlan, Grid};
use local_charts_market_core::market::futures::{CloseBasis, ContinuousAdjustment};
use local_charts_market_core::market::history;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::time::Duration;

/// Some 130 sessions of minutes, or every day there is.
const MOST_CANDLES: usize = 50_000;
/// A page for a series that did not answer a longer one.
const STEP: usize = 2_000;
/// Decades of days are a small answer, and one request does what four would.
const DAYS: usize = 8_000;
/// A page of minutes on a chart that trades more than the regular session: what a chart with
/// studies pages back to.
const LONG_SESSION: usize = 5_000;
/// The same of regular sessions. The program is asked for whole days and at most a year of them,
/// which holds this many half hours. A page it cut short would read as the start of the history.
const REGULAR_SESSION: usize = 4_000;
/// New York's regular session. A shorter one fills fewer of the days asked for.
const NEW_YORK_SESSION_MS: i64 = 390 * 60_000;
/// The most base candles read as a stream the program keeps current. More are read as dated pages,
/// which a chart's studies share.
const STREAMED: usize = 2_500;
/// How long a series is read in steps after a longer page failed.
const STEPS_FOR_MS: i64 = 10 * 60_000;

/// The first date a chart of extended days shows, as days since the epoch: 2007-01-01. The program
/// answers older dates with the regular session's bar and says nothing of it (measured 2026-12-28:
/// about half of 2006 on `AAPL` and almost all before; from 2007 on, `AAPL`, `KO`, `JPM` and `SPY`
/// have the extended hours), so the chart starts here instead of changing its meaning on the way.
const EXTENDED_DAYS_FROM: i64 = 13_514;
const DAY_MS: i64 = 86_400_000;

struct Session<'a, const PAGE: usize> {
    venue: &'a Ibkr,
    hours: SessionMode,
    adjustment: ContinuousAdjustment,
    close_basis: CloseBasis,
    /// How many base candles are wanted in all, over however many pages.
    whole: usize,
}

impl<const PAGE: usize> KlineEndpoint for Session<'_, PAGE> {
    const SOURCE: DataSource = DataSource::Ibkr;
    const PAGING: Paging = Paging {
        page: PAGE,
        max_candles: MOST_CANDLES,
        pause: Duration::ZERO,
        history_start: HistoryStart::ShortPage,
    };

    fn fold_plan(
        &self,
        symbol: &VenueSymbol,
        timeframe: Timeframe,
    ) -> Result<FoldPlan, ProviderError> {
        market_plan(symbol, timeframe)
    }

    /// Interactive Brokers can take very long over the years before a stock was listed, or never
    /// answer for them. Shorter pages still get what there is. This is the one place that asks
    /// again: a page that failed costs one more request, unless that one is answered.
    ///
    /// A long page of a market that trades less than its session, or not every minute, can come
    /// back short with years before it. It goes on in steps, whose spare days are a larger part of
    /// them, until one is short as well. It may so hold more than `limit`.
    fn page(
        &self,
        id: &str,
        base: Timeframe,
        limit: usize,
        before: Option<i64>,
    ) -> Result<Vec<Kline>, ProviderError> {
        // A continuous future has no dated pages.
        let splits = PAGE != MOST_CANDLES && limit > STEP;
        let now = self.venue.clock.now_ms();
        if !splits || !self.venue.reads_in_steps(id, base, now) {
            let read = self.read(id, base, limit, before);
            let answer = match read {
                Ok(held) if splits && base.is_intraday() => self.reach_back(id, base, limit, held),
                answer => answer,
            };
            match answer {
                Err(Failure::Length(error)) if PAGE != MOST_CANDLES => {
                    // Also for a page that is short itself: the next attempt would come here again.
                    if self.whole > history::PAGE {
                        self.venue.read_in_steps(id, base, now);
                    }
                    if !splits {
                        return Err(error);
                    }
                }
                answer => return answer.map_err(Failure::into_error),
            }
        }
        let steps = Paging {
            page: STEP,
            ..Self::PAGING
        };
        steps.back(0, before.unwrap_or(now + 1), limit, |after, wanted| {
            self.read(id, base, wanted, Some(after))
                .map_err(Failure::into_error)
        })
    }
}

/// Why a page was not read.
enum Failure {
    /// The day feed did not answer it, or refused it for how far back it reaches.
    Length(ProviderError),
    Other(ProviderError),
}

impl Failure {
    fn into_error(self) -> ProviderError {
        match self {
            Self::Length(error) | Self::Other(error) => error,
        }
    }
}

impl From<ProviderError> for Failure {
    fn from(error: ProviderError) -> Self {
        Self::Other(error)
    }
}

impl<const PAGE: usize> Session<'_, PAGE> {
    /// `held` and what is before it, up to `limit` or a step that comes back short.
    fn reach_back(
        &self,
        id: &str,
        base: Timeframe,
        limit: usize,
        mut held: Vec<Kline>,
    ) -> Result<Vec<Kline>, Failure> {
        while held.len() < limit
            && let Some(first) = held.first().map(|first| first.open_time)
        {
            let mut step = self.read(id, base, STEP, Some(first))?;
            let short = step.len() < STEP;
            step.append(&mut held);
            held = step;
            if short {
                break;
            }
        }
        Ok(held)
    }

    /// A page as one request, and one more for the nights of a day of all hours.
    fn read(
        &self,
        id: &str,
        base: Timeframe,
        limit: usize,
        before: Option<i64>,
    ) -> Result<Vec<Kline>, Failure> {
        let ticker = wire::ticker(id);
        let listing = local_charts_market_core::market::ibkr_listing::parse(id);
        let foreign = listing.is_some();
        let feeds = BarFeeds::for_futures(
            listing,
            self.hours,
            self.adjustment,
            self.close_basis,
            base,
        );
        let hours = feeds.hours;
        let earliest = if hours == SessionMode::ExtendedDays {
            EXTENDED_DAYS_FROM * DAY_MS
        } else {
            i64::MIN
        };
        if before.is_some_and(|before| before <= earliest) {
            return Ok(Vec::new());
        }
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
            feed: feeds.primary,
            ticker: &ticker,
            length: base,
            before_ms: before,
            count,
        };
        let bars = match self.venue.gateway.bars(&request) {
            Ok(bars) => bars,
            // A quiet SMART page does not rule out prints on the separate venue.
            Err(error) if hours == SessionMode::Hours24 && is_no_data(&error) => Vec::new(),
            // Nothing before what was held: the start of the history, not a failure.
            Err(error) if before.is_some() && is_no_data(&error) => return Ok(Vec::new()),
            Err(error) if error.is_for_its_length() => {
                return Err(Failure::Length(provider_error(error)));
            }
            Err(error) => return Err(provider_error(error).into()),
        };
        // The additional venue can include weekend trading as well as the 20:00 ET
        // gap in SMART. Keep only the chart's trading days. In overlapping history
        // the consolidated candle wins as a whole, including its volume.
        let night = if let Some(feed) = feeds.night {
            match self.venue.gateway.bars(&BarsRequest { feed, ..request }) {
                Ok(bars) => bars,
                Err(error) => {
                    let error = provider_error(error);
                    match error.kind {
                        ErrorKind::NoData => Vec::new(),
                        // The same ticker was accepted on SMART. The separate route
                        // may lack coverage for it or reject the account's entitlement.
                        ErrorKind::NotInPlan | ErrorKind::UnknownSymbol => {
                            return Err(ProviderError::new(
                                DataSource::Ibkr,
                                ErrorKind::OvernightUnavailable,
                            )
                            .into());
                        }
                        _ => return Err(error.into()),
                    }
                }
            }
        } else {
            Vec::new()
        };
        let grid = listing.map_or_else(|| hours.grid(), |listing| listing.grid());
        let mut candles = normalize(
            night
                .into_iter()
                .chain(bars)
                .filter_map(|bar| bar.candle(base, grid))
                .filter(|candle| {
                    foreign || !base.is_intraday() || grid.is_trading(candle.open_time)
                })
                .collect(),
        );
        candles.retain(|candle| candle.open_time >= earliest);
        if let Some(before) = before {
            candles.retain(|candle| candle.open_time < before);
        } else if hours == SessionMode::Hours24 && candles.is_empty() {
            return Err(ProviderError::new(DataSource::Ibkr, ErrorKind::NoData).into());
        }
        candles.drain(..candles.len().saturating_sub(limit));
        Ok(candles)
    }
}

fn is_no_data(error: &crate::ports::gateway::Error) -> bool {
    provider_error(error.clone()).kind == ErrorKind::NoData
}

impl Bar {
    /// A bar as a candle of `length`, or `None` for one with a price that is no number.
    pub fn candle(self, length: Timeframe, grid: Grid) -> Option<Kline> {
        let open_time = self.stamp.open_ms(grid)?;
        let close_time = if matches!(self.stamp, Stamp::Day(_))
            && (grid.is_forex_day() || matches!(grid, Grid::Zoned(_)))
        {
            grid.next_bucket_start_ms(length, open_time)
                .checked_sub(1)?
        } else {
            open_time.checked_add(length.nominal_ms() - 1)?
        };
        [self.open, self.high, self.low, self.close]
            .iter()
            .all(|price| price.is_finite())
            .then_some(Kline {
                open_time,
                close_time,
                open: self.open,
                high: self.high,
                low: self.low,
                close: self.close,
                volume: self
                    .volume
                    .filter(|volume| volume.is_finite() && *volume >= 0.0)
                    .unwrap_or(f64::NAN),
            })
    }
}

impl CandleSource for Ibkr {
    fn fetch_dividend_adjusted_daily(
        &self,
        request: &CandleRequest<'_>,
    ) -> Result<Vec<Kline>, ProviderError> {
        adjusted_daily(DataSource::Ibkr, request, |id, span| {
            // ADJUSTED_LAST has no dated pages. One blank-ended window must reach the
            // entire history requested. Its results never enter a TRADES subscription.
            let bars = self
                .gateway
                .bars(&BarsRequest {
                    feed: BarFeed::AdjustedLast,
                    ticker: &wire::ticker(id),
                    length: Timeframe::DAY_1,
                    count: span.count().min(MOST_CANDLES),
                    before_ms: match span {
                        Span::Latest(_) => None,
                        Span::Between { end_ms, .. } => Some(end_ms),
                    },
                })
                .map_err(provider_error)?;
            bars.into_iter()
                .map(|bar| {
                    let malformed =
                        || ProviderError::malformed(DataSource::Ibkr, "invalid adjusted day");
                    if !matches!(bar.stamp, Stamp::Day(_)) {
                        return Err(malformed());
                    }
                    bar.candle(Timeframe::DAY_1, Grid::UsEquities)
                        .ok_or_else(malformed)
                })
                .collect()
        })
    }

    /// A series is one program's: its pages and nights are separate questions, between which another
    /// program can take over.
    fn fetch_candles(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
        for _ in 0..2 {
            let program = self.gateway.program();
            let candles = self.read_candles(request);
            if self.gateway.program() == program {
                return candles;
            }
        }
        Err(ProviderError::interrupted(DataSource::Ibkr))
    }
}

impl Ibkr {
    fn read_candles(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
        let symbol = request.symbol.clone().for_timeframe(request.timeframe);
        let hours = symbol.session();
        let adjustment = symbol.continuous_adjustment();
        let close_basis = symbol.close_basis();
        let now = self.clock.now_ms();
        let request = CandleRequest {
            symbol: &symbol,
            ..*request
        };
        if DataSource::Ibkr.is_continuous_future(symbol.as_str()) {
            // IBKR only accepts a window ending now on CONTFUT. Fetch that
            // window once, rather than re-reading it for each earlier page.
            return kline_endpoint::candles(
                &Session::<MOST_CANDLES> {
                    venue: self,
                    hours,
                    adjustment,
                    close_basis,
                    whole: MOST_CANDLES,
                },
                now,
                &request,
            );
        }
        let plan = market_plan(&symbol, request.timeframe)?;
        let whole = plan.base_count(request.span.count());
        // The newest of a day of all hours begins in the evening before it, which only the stream is
        // known to show.
        let streamed_day = hours == SessionMode::ExtendedDays
            && matches!(request.span, Span::Latest(_))
            && plan.base() == Timeframe::DAY_1;
        if whole > STEP && !streamed_day {
            let paged = CandleRequest {
                span: match request.span {
                    Span::Latest(max) if whole > STREAMED => Span::Between {
                        start_ms: 0,
                        end_ms: now + 1,
                        max,
                    },
                    span => span,
                },
                ..request
            };
            let listing = local_charts_market_core::market::ibkr_listing::parse(symbol.as_str());
            // Counted from New York's session, a year of a shorter one would come short of a page
            // and read as the start of the history.
            let short = listing.is_some_and(|listing| {
                listing.schedule().is_some_and(|schedule| {
                    let week = schedule.open_week();
                    week.ms < week.days * NEW_YORK_SESSION_MS
                })
            });
            if plan.base() == Timeframe::DAY_1 {
                return kline_endpoint::candles(
                    &Session::<DAYS> {
                        venue: self,
                        hours,
                        adjustment,
                        close_basis,
                        whole,
                    },
                    now,
                    &paged,
                );
            }
            if short {
                return kline_endpoint::candles(
                    &Session::<STEP> {
                        venue: self,
                        hours,
                        adjustment,
                        close_basis,
                        whole,
                    },
                    now,
                    &paged,
                );
            }
            return if hours.is_regular() || listing.is_some() {
                kline_endpoint::candles(
                    &Session::<REGULAR_SESSION> {
                        venue: self,
                        hours,
                        adjustment,
                        close_basis,
                        whole,
                    },
                    now,
                    &paged,
                )
            } else {
                kline_endpoint::candles(
                    &Session::<LONG_SESSION> {
                        venue: self,
                        hours,
                        adjustment,
                        close_basis,
                        whole,
                    },
                    now,
                    &paged,
                )
            };
        }
        kline_endpoint::candles(
            &Session::<STEP> {
                venue: self,
                hours,
                adjustment,
                close_basis,
                whole,
            },
            now,
            &request,
        )
    }
}

impl Ibkr {
    /// Whether a long page of `timeframe` failed for its length a short while ago: a chart that
    /// wants any older candles then does better with a short one.
    pub fn answers_short_pages(&self, symbol: &VenueSymbol, timeframe: Timeframe) -> bool {
        let symbol = symbol.clone().for_timeframe(timeframe);
        market_plan(&symbol, timeframe).is_ok_and(|plan| {
            self.reads_in_steps(symbol.as_str(), plan.base(), self.clock.now_ms())
        })
    }

    fn reads_in_steps(&self, id: &str, base: Timeframe, now: i64) -> bool {
        lock(&self.in_steps)
            .get(&(id.to_owned(), base))
            .is_some_and(|since| (0..STEPS_FOR_MS).contains(&(now - since)))
    }

    fn read_in_steps(&self, id: &str, base: Timeframe, now: i64) {
        let series = (id.to_owned(), base);
        let mut in_steps = lock(&self.in_steps);
        in_steps.retain(|_, since| (0..STEPS_FOR_MS).contains(&(now - *since)));
        in_steps.insert(series, now);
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
    fn adjusted_daily_uses_a_single_history_request_for_a_long_lookback() {
        use crate::ports::fakes::GatewayAsked;
        let rig = Rig::new();
        let day = 86_400_000;
        let start = days_from_civil(2000, 1, 3);
        let end = start + 10_000;
        let raw: Vec<_> = (start..end)
            .filter(|d| is_trading_day(*d))
            .map(|d| daily_bar(d, 100., Some(50.)))
            .collect();
        let count = raw.len();
        assert!(count > 6_000);
        rig.gateway.answer_bars(raw);
        let bars = Ibkr::new(&rig.context())
            .fetch_dividend_adjusted_daily(&CandleRequest::between(
                &VenueSymbol::new(DataSource::Ibkr, "BRK.B").in_session(SessionMode::Hours24),
                Timeframe::DAY_1,
                (start + 1) * day,
                end * day,
                10_000,
            ))
            .unwrap();
        assert_eq!(bars.len(), count - 1);
        assert_eq!(bars[0].open_time, (start + 1) * day);
        assert_eq!(bars[0].close, 100.);
        assert_eq!(bars[0].volume, 50.);
        assert_eq!(
            rig.gateway.asked(),
            [GatewayAsked::Bars {
                feed: BarFeed::AdjustedLast,
                ticker: "BRK B".into(),
                length: Timeframe::DAY_1,
                count: 10_000,
                before_ms: Some(end * day),
            }]
        );
    }

    #[test]
    fn a_day_and_its_night_come_from_the_same_program() {
        let minute = 60_000;
        // Wednesday 2026-12-16, 10:00 and 20:30 the evening before in New York.
        let day = days_from_civil(2026, 12, 16) * DAY_MS + 15 * 60 * minute;
        let night = day - 13 * 60 * minute - 30 * minute;
        let at = |at: i64, price: f64| Bar {
            stamp: Stamp::Instant(at),
            ..daily_bar(0, price, Some(1.0))
        };
        let symbol = VenueSymbol::new(DataSource::Ibkr, "AAPL").in_session(SessionMode::Hours24);
        let request = CandleRequest::latest(&symbol, Timeframe::MINUTE_1, 10);
        let rig = Rig::new();
        rig.gateway.turn_after_bars(1);
        for price in [10.0, 20.0, 20.0, 20.0] {
            rig.gateway
                .answer_bars(vec![at(day, price), at(night, price)]);
        }
        let candles = Ibkr::new(&rig.context()).fetch_candles(&request).unwrap();
        assert_eq!(candles.len(), 2);
        assert!(candles.iter().all(|candle| candle.close == 20.0));
        // They take turns: no series is made of that.
        let rig = Rig::new();
        rig.gateway.turn_after_bars(1).turn_after_bars(3);
        for _ in 0..4 {
            rig.gateway.answer_bars(vec![at(day, 10.0)]);
        }
        let error = Ibkr::new(&rig.context()).fetch_candles(&request);
        assert_eq!(error.unwrap_err().kind, ErrorKind::Interrupted);
    }

    #[test]
    fn adjusted_daily_refuses_other_assets_bad_prices_and_denied_history_without_fallback() {
        let rig = Rig::new();
        let venue = Ibkr::new(&rig.context());
        for (source, symbol, tf) in [
            (DataSource::Ibkr, "AAPL", Timeframe::MINUTE_1),
            (
                DataSource::Ibkr,
                "MES@CME.USD.CONTFUT.711280073",
                Timeframe::DAY_1,
            ),
            (DataSource::Ibkr, "000660@KSE.KRW.12345", Timeframe::DAY_1),
            (DataSource::Yahoo, "AAPL", Timeframe::DAY_1),
        ] {
            assert!(
                venue
                    .fetch_dividend_adjusted_daily(&CandleRequest::latest(
                        &VenueSymbol::new(source, symbol),
                        tf,
                        10
                    ))
                    .is_err()
            );
        }
        assert!(rig.gateway.asked().is_empty());
        let market = VenueSymbol::new(DataSource::Ibkr, "AAPL");
        let request = CandleRequest::latest(&market, Timeframe::DAY_1, 10);
        for price in [0.0, f64::NAN, f64::INFINITY] {
            rig.gateway.answer_bars(vec![
                daily_bar(20_800, 90., Some(100.)),
                daily_bar(20_801, price, None),
            ]);
            assert!(matches!(
                venue
                    .fetch_dividend_adjusted_daily(&request)
                    .unwrap_err()
                    .kind,
                ErrorKind::Malformed(_)
            ));
        }
        rig.gateway
            .fail_bars(crate::ports::gateway::Error::Refused {
                code: 162,
                message: "No market data permissions".into(),
            });
        assert_eq!(
            venue
                .fetch_dividend_adjusted_daily(&request)
                .unwrap_err()
                .kind,
            ErrorKind::NotInPlan
        );
        assert_eq!(rig.gateway.asked().len(), 4);
    }

    #[test]
    fn a_globex_daily_candle_starts_in_the_same_bucket_as_sunday_evening() {
        let monday = days_from_civil(2026, 12, 28);
        let candle = daily_bar(monday, 7000., Some(19.))
            .candle(Timeframe::DAY_1, Grid::Globex)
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

    #[test]
    fn continuous_and_dated_futures_route_each_adjustment_and_close_basis_to_its_own_feed() {
        use crate::ports::fakes::GatewayAsked;
        let cont = "MES@CME.USD.CONTFUT.711280073";
        let dated = "MESH7@CME.USD.FUT.711280073";
        let day = days_from_civil(2026, 12, 28);

        for (symbol, adjustment, basis, timeframe, expected_feed) in [
            (
                cont,
                ContinuousAdjustment::AsTraded,
                CloseBasis::LastTrade,
                Timeframe::DAY_1,
                BarFeed::Extended,
            ),
            (
                cont,
                ContinuousAdjustment::AsTraded,
                CloseBasis::Settlement,
                Timeframe::DAY_1,
                BarFeed::FuturesSettlement,
            ),
            (
                cont,
                ContinuousAdjustment::BackAdjusted,
                CloseBasis::LastTrade,
                Timeframe::DAY_1,
                BarFeed::ContinuousBackAdjusted,
            ),
            (
                cont,
                ContinuousAdjustment::BackAdjusted,
                CloseBasis::Settlement,
                Timeframe::DAY_1,
                BarFeed::ContinuousBackAdjustedSettlement,
            ),
            // Weekly folds from daily bars, preserving settlement close basis.
            (
                cont,
                ContinuousAdjustment::BackAdjusted,
                CloseBasis::Settlement,
                Timeframe::WEEK_1,
                BarFeed::ContinuousBackAdjustedSettlement,
            ),
            // Intraday ignores daily settlement basis while keeping back-adjustment.
            (
                cont,
                ContinuousAdjustment::BackAdjusted,
                CloseBasis::Settlement,
                Timeframe::HOUR_1,
                BarFeed::ContinuousBackAdjusted,
            ),
            // Dated futures support settlement vs last-trade on daily bars, ignoring back-adjust.
            (
                dated,
                ContinuousAdjustment::BackAdjusted,
                CloseBasis::Settlement,
                Timeframe::DAY_1,
                BarFeed::FuturesSettlement,
            ),
            (
                dated,
                ContinuousAdjustment::BackAdjusted,
                CloseBasis::LastTrade,
                Timeframe::DAY_1,
                BarFeed::Extended,
            ),
        ] {
            let rig = Rig::new();
            if timeframe.is_intraday() {
                let open = days_from_civil(2026, 12, 28) * DAY_MS + 15 * 3_600_000;
                rig.gateway.answer_bars(vec![Bar {
                    stamp: Stamp::Instant(open),
                    open: 6000.0,
                    high: 6010.0,
                    low: 5995.0,
                    close: 6005.0,
                    volume: Some(100.0),
                }]);
            } else {
                rig.gateway
                    .answer_bars(vec![daily_bar(day, 6000.0, Some(100.0))]);
            }
            let market = VenueSymbol::new(DataSource::Ibkr, symbol)
                .with_continuous_adjustment(adjustment)
                .with_close_basis(basis);
            let _ = Ibkr::new(&rig.context())
                .fetch_candles(&CandleRequest::latest(&market, timeframe, 10))
                .unwrap();
            let asked = rig.gateway.asked();
            assert_eq!(asked.len(), 1, "{symbol} {adjustment:?} {basis:?} {timeframe}");
            let GatewayAsked::Bars { feed, .. } = asked[0] else {
                panic!("expected bars request");
            };
            assert_eq!(
                feed, expected_feed,
                "{symbol} {adjustment:?} {basis:?} {timeframe}"
            );
        }
    }
}
