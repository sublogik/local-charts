//! How the Gateway's live price moves the candle that is forming. The bars it sends trail the price by
//! some seconds and are the record: a price never starts a candle, and a refresh replaces what it drew.
//!
//! `workspace::chart::live` still has these rules of its own; it moves here in a change of its own, so
//! until then a change to one is a change to both.

use super::{LiveFeed, LivePrice};
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::ibkr_listing::{self, Kind};
use local_charts_market_core::market::live::extend_live;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{Kline, Timeframe, VenueSymbol};

/// How long a live price is drawn over what a refresh brings: after this the bars have had time to
/// hold it too.
const PRICE_HOLDS_MS: i64 = 10_000;
/// The same for a continuous future, whose bars are an answer that can be reused for 30 s.
const CONTINUOUS_PRICE_HOLDS_MS: i64 = 40_000;

/// Whether a trade at `at_ms` belongs to a candle of `timeframe` of `market`. A stock's candles of a
/// day and longer hold its regular session alone, or all of the exchanges' hours where that is asked
/// for, and the live price also brings the trades around them; a shorter candle's own grid leaves
/// those out.
fn counts_in_candle(market: &VenueSymbol, timeframe: Timeframe, at_ms: i64) -> bool {
    if !timeframe.is_intraday() && market.close_basis().is_settlement() {
        // Settlement-based daily bars close on the official exchange settlement price;
        // never overwrite a settled bar with an extended-hours last trade.
        return false;
    }
    if market.session() == SessionMode::ExtendedDays {
        return market.grid().is_trading(at_ms);
    }
    let regular = match ibkr_listing::parse(market.as_str()).map(|listing| listing.grid()) {
        None | Some(Grid::CboeFull) => Grid::UsEquities,
        Some(grid) => grid,
    };
    timeframe.is_intraday() || !regular.is_us_session() || regular.is_trading(at_ms)
}

/// The prices seen of the candle that is forming.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Forming {
    /// When it opened and the highest and lowest of them: a wick they drew stays when the refresh
    /// that comes next does not hold it yet.
    range: Option<(i64, f64, f64)>,
}

impl Forming {
    /// Puts the live price of `feed` in the last of `candles`, the series of `market` at `timeframe`.
    /// Returns when the price came if that candle is the one it belongs to: a price for one that has
    /// not opened yet, or outside the hours that are shown, moves nothing.
    pub(crate) fn follow(
        &mut self,
        market: &VenueSymbol,
        timeframe: Timeframe,
        candles: &mut Vec<Kline>,
        feed: LiveFeed,
        now_ms: i64,
    ) -> Option<i64> {
        let continuous = ibkr_listing::parse(market.as_str())
            .is_some_and(|listing| listing.kind == Kind::ContinuousFuture);
        let holds = if continuous {
            CONTINUOUS_PRICE_HOLDS_MS
        } else {
            PRICE_HOLDS_MS
        };
        let Some(LivePrice { price, at_ms }) = feed.price.filter(|live| {
            (0..holds).contains(&now_ms.saturating_sub(live.at_ms))
                && counts_in_candle(market, timeframe, live.at_ms)
        }) else {
            return None;
        };
        let came_ms = at_ms;
        let Some(open_ms) = candles.last().map(|candle| candle.open_time) else {
            return None;
        };
        let grid = market.grid();
        let at_ms = grid.candle_time_ms(at_ms);
        let same_bar = grid.is_traded(timeframe, at_ms)
            && grid.bucket_start_ms(timeframe, at_ms) == grid.bucket_start_ms(timeframe, open_ms);
        if !same_bar {
            return None;
        }
        let (high, low) = match self.range {
            Some((of, high, low)) if of == open_ms => (high.max(price), low.min(price)),
            _ => (price, price),
        };
        self.range = Some((open_ms, high, low));
        let seen = Kline {
            open_time: at_ms,
            close_time: at_ms,
            open: price,
            high,
            low,
            close: price,
            volume: 0.0,
        };
        let _ = extend_live(grid, timeframe, candles, &seen);
        Some(came_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::DataSource;

    fn candle(open_time: i64, close: f64) -> Kline {
        Kline {
            open_time,
            close_time: open_time + 1,
            open: close,
            high: close,
            low: close,
            close,
            volume: 5.0,
        }
    }

    fn at(price: f64, at_ms: i64) -> LiveFeed {
        LiveFeed {
            price: Some(LivePrice { price, at_ms }),
            delayed: false,
            taken: false,
        }
    }

    #[test]
    fn a_price_moves_the_last_candle_and_a_refresh_does_not_take_its_wick_away() {
        let market = VenueSymbol::new(DataSource::Ibkr, "ES@CME.USD.CONTFUT.1");
        let tf = Timeframe::MINUTE_30;
        // Wednesday 2026-12-16, 10:30 in New York.
        let open = 1_797_435_000_000;
        let bars = vec![candle(open - 1_800_000, 7_440.0), candle(open, 7_445.0)];
        let mut held = bars.clone();
        let mut forming = Forming::default();
        let now = open + 60_000;
        forming.follow(&market, tf, &mut held, at(7_430.0, now), now);
        assert_eq!((held[1].low, held[1].close), (7_430.0, 7_430.0));
        assert_eq!((held[1].open, held[1].volume), (7_445.0, 5.0));
        // A refresh that does not hold it yet, then another price.
        held = bars.clone();
        let next = at(7_451.25, now + 1_000);
        forming.follow(&market, tf, &mut held, next, now + 1_000);
        assert_eq!(
            (held[1].low, held[1].high, held[1].close),
            (7_430.0, 7_451.25, 7_451.25)
        );
        // Long after, the bars hold every trade there was.
        held = bars.clone();
        forming.follow(&market, tf, &mut held, next, now + 60_000);
        assert_eq!(held, bars);
        // The next bar is never opened by a price.
        let later = at(7_460.0, open + 1_800_000);
        let came = forming.follow(&market, tf, &mut held, later, open + 1_800_000);
        assert_eq!(came, None);
        assert_eq!(held, bars);
    }

    #[test]
    fn a_shares_daily_candle_takes_the_prices_of_the_hours_it_holds() {
        // Wednesday 2026-12-16, 17:00 in New York: after the regular session.
        let evening: i64 = 1_797_458_400_000;
        let day = evening - evening.rem_euclid(86_400_000);
        for (session, moved) in [
            (SessionMode::Regular, false),
            (SessionMode::ExtendedDays, true),
        ] {
            let market = VenueSymbol::new(DataSource::Ibkr, "AAPL")
                .in_session(session)
                .for_timeframe(Timeframe::DAY_1);
            let mut held = vec![candle(day, 190.0)];
            let came = Forming::default().follow(
                &market,
                Timeframe::DAY_1,
                &mut held,
                at(191.0, evening),
                evening,
            );
            assert_eq!(held[0].close == 191.0, moved, "{session:?}");
            assert_eq!(came, moved.then_some(evening), "{session:?}");
        }
    }
}
