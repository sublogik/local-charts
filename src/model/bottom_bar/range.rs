//! Fit a period to the newest visible trading day, including in a replay.
//! Intervals are the preferred resolution, then progressively coarser ones
//! when the focused listing cannot provide it.
use local_charts_market_core::{
    Kline, Timeframe,
    calendar::{civil_from_days, days_from_civil},
    market::{bucket::Grid, session::forex},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Range {
    Day,
    FiveDays,
    Month,
    Quarter,
    HalfYear,
    Ytd,
    Year,
    FiveYears,
    All,
}

pub const DAY_MS: i64 = 86_400_000;

impl Range {
    pub const ALL: [Self; 9] = [
        Self::Day,
        Self::FiveDays,
        Self::Month,
        Self::Quarter,
        Self::HalfYear,
        Self::Ytd,
        Self::Year,
        Self::FiveYears,
        Self::All,
    ];

    pub fn interval(self, serves: impl Fn(&Timeframe) -> bool) -> Option<Timeframe> {
        use Timeframe as T;
        let choices = [
            T::MINUTE_1,
            T::MINUTE_5,
            T::MINUTE_15,
            T::MINUTE_30,
            T::HOUR_1,
            T::HOUR_4,
            T::DAY_1,
            T::WEEK_1,
            T::MONTH_1,
        ];
        // The intervals of the approved chart for each preset.
        let preferred = match self {
            Self::Day => 1,
            Self::FiveDays => 2,
            Self::Month => 4,
            Self::Quarter | Self::HalfYear | Self::Ytd | Self::Year => 6,
            Self::FiveYears | Self::All => 8,
        };
        choices[preferred..]
            .iter()
            .chain(choices[..preferred].iter().rev())
            .copied()
            .find(serves)
    }

    pub fn fit(self, grid: Grid, timeframe: Timeframe, candles: &[Kline]) -> Option<Fit> {
        let day_of = |bar: &Kline| grid.trading_day(bar.open_time);
        let last = day_of(candles.last()?);
        let mut day = self.start_day(grid, last);
        if self != Self::All {
            // A holiday at the boundary does not call for another page.
            while day < last
                && if grid.is_us_session() {
                    !grid.exchanges().is_trading_day(day)
                } else if grid.is_forex_day() || grid == Grid::WeekdayUtc {
                    !forex::is_trading_day(day)
                } else {
                    false
                }
            {
                day += 1;
            }
        }
        let start = candles.partition_point(|c| day_of(c) < day);
        let first = &candles[0];
        let needs_older = match self {
            Self::All => true,
            _ if day_of(first) != day => day_of(first) > day,
            _ if !timeframe.is_intraday() => false,
            _ if grid.is_us_session() => first.open_time > grid.day_open_ms(day),
            _ => first.open_time > grid.bucket_start_ms(Timeframe::DAY_1, first.open_time),
        };
        Some(Fit {
            count: candles.len() - start,
            needs_older,
        })
    }

    fn start_day(self, grid: Grid, last: i64) -> i64 {
        let (year, month, date) = civil_from_days(last);
        let months = match self {
            Self::Day => return last,
            Self::FiveDays => {
                let mut day = last;
                for _ in 1..5 {
                    day -= 1;
                    while if grid.is_us_session() {
                        !grid.exchanges().is_trading_day(day)
                    } else if grid.is_forex_day() || grid == Grid::WeekdayUtc {
                        !forex::is_trading_day(day)
                    } else {
                        false
                    } {
                        day -= 1;
                    }
                }
                return day;
            }
            Self::Ytd => return days_from_civil(year, 1, 1),
            Self::Month => 1,
            Self::Quarter => 3,
            Self::HalfYear => 6,
            Self::Year => 12,
            Self::FiveYears => 60,
            Self::All => return i64::MIN,
        };
        let start = year * 12 + month - 1 - months;
        let next = start + 1;
        days_from_civil(start.div_euclid(12), start.rem_euclid(12) + 1, date)
            .min(days_from_civil(next.div_euclid(12), next.rem_euclid(12) + 1, 1) - 1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fit {
    pub count: usize,
    pub needs_older: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_clamp_and_sessions_skip_the_exchange_holidays() {
        let day = days_from_civil;
        assert_eq!(
            Range::Month.start_day(Grid::Utc, day(2024, 3, 31)),
            day(2024, 2, 29)
        );
        assert_eq!(
            Range::Year.start_day(Grid::Utc, day(2024, 2, 29)),
            day(2023, 2, 28)
        );
        assert_eq!(
            Range::Ytd.start_day(Grid::Utc, day(2026, 1, 1)),
            day(2026, 1, 1)
        );
        let monday = day(2026, 11, 30);
        assert_eq!(
            Range::FiveDays.start_day(Grid::UsEquities, monday),
            day(2026, 11, 23)
        );
        assert_eq!(
            Range::FiveDays.start_day(Grid::Toronto, monday),
            day(2026, 11, 24)
        );
        assert_eq!(
            Range::FiveDays.start_day(Grid::Utc, monday),
            day(2026, 11, 26)
        );
    }

    #[test]
    fn resolution_must_be_supported_by_the_listing() {
        assert_eq!(Range::Day.interval(|_| true), Some(Timeframe::MINUTE_5));
        assert_eq!(
            Range::Day.interval(|t| *t == Timeframe::HOUR_1),
            Some(Timeframe::HOUR_1)
        );
        assert_eq!(
            Range::All.interval(|t| *t == Timeframe::DAY_1),
            Some(Timeframe::DAY_1)
        );
        assert_eq!(Range::Year.interval(|_| false), None);
    }
}
