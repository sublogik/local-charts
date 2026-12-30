//! The venue's wall-clock session, independent of the bars selected for a chart,
//! the time of its last print, and the permissions of a particular account.
use super::{DAY_MS, ExtendedSession, Grid, forex};
use crate::DataSource;
use crate::market::schedule::{Clock, Schedule};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Closed,
    Extended(ExtendedSession),
    Open,
}

/// A schedule the app actually knows. An unknown venue is not a 24-hour one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hours {
    UsStock,
    Regular(Grid),
    Exchange(&'static Schedule),
    Continuous,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Span {
    pub start_ms: i64,
    pub end_ms: i64,
    pub phase: Phase,
}

#[derive(Debug)]
pub struct Timeline {
    pub spans: Vec<Span>,
    /// Exchange noon need not be halfway between two local midnights.
    pub noon_ms: i64,
    pub next: Option<(i64, Phase)>,
}

impl Hours {
    pub fn for_market(source: DataSource, symbol: &str) -> Option<Self> {
        if matches!(
            source,
            DataSource::Formula | DataSource::Custom | DataSource::CoinMarketCap
        ) || source.is_prediction_market()
            || source.counts_down_only_while_said_open()
            || source.is_shutting_synthetic(symbol)
        {
            return None;
        }
        if let Some(schedule) = source.schedule(symbol) {
            return Some(Self::Exchange(schedule));
        }
        let grid = source.market_grid(symbol);
        if grid == Grid::UsEquities && source.has_extended_hours(symbol) {
            Some(Self::UsStock)
        } else if grid.is_us_session() || grid.is_forex_day() {
            Some(Self::Regular(grid))
        } else if source.is_forex() {
            Some(Self::Regular(Grid::Forex))
        } else if grid == Grid::Utc
            && source.syminfo_kind(symbol) == "crypto"
            && !source.is_line_chart()
        {
            Some(Self::Continuous)
        } else {
            None
        }
    }

    pub fn phase(self, at: i64) -> Phase {
        let open = match self {
            Self::UsStock => {
                if Grid::UsEquities.is_trading(at) {
                    return Phase::Open;
                }
                if Grid::UsExtended.is_trading(at) {
                    let early = at < super::open_ms(super::local_day(at));
                    return Phase::Extended(if early {
                        ExtendedSession::Pre
                    } else {
                        ExtendedSession::Post
                    });
                }
                // The 20:00 boundary starts the next trade date, even when
                // the preceding day is a Sunday. A tape's late print cannot
                // extend the session clock by an extra minute.
                if Grid::Us24h.is_trading(at) {
                    return Phase::Extended(ExtendedSession::Overnight);
                }
                false
            }
            Self::Regular(grid) => grid.is_market_open(at),
            Self::Exchange(schedule) => schedule.is_open(at),
            Self::Continuous => true,
        };
        if open { Phase::Open } else { Phase::Closed }
    }

    pub fn local_ms(self, at: i64) -> i64 {
        match self {
            Self::Continuous => at,
            Self::Exchange(schedule) => schedule.clock().local_ms(at),
            _ => Clock::NewYork.local_ms(at),
        }
    }

    /// The midnight on the market's own clock at which the date of `at` began.
    pub fn midnight_ms(self, at: i64) -> i64 {
        self.instant(self.local_ms(at).div_euclid(DAY_MS), 0)
    }

    pub fn zone(self) -> &'static str {
        match self {
            Self::Continuous => "UTC",
            Self::Regular(Grid::Toronto) => "America/Toronto",
            Self::Exchange(s) => match s.clock() {
                Clock::Zone(zone) => zone.name,
                Clock::London => "Europe/London",
                Clock::CentralEurope => "CET/CEST",
                Clock::NewYork => "America/New_York",
            },
            _ => "America/New_York",
        }
    }

    // Use the offset at each edge. The two midnights can be 23 or 25 hours apart.
    fn instant(self, day: i64, offset: i64) -> i64 {
        let local = day * DAY_MS + offset;
        let estimate = local + (local - self.local_ms(local));
        estimate + (local - self.local_ms(estimate))
    }

    /// Only called for the expanded popover. Visit schedule boundaries, never
    /// poll the feed or scan a day minute by minute.
    fn edges(self, day: i64, out: &mut Vec<i64>) {
        out.clear();
        let start = self.instant(day, 0);
        let end = self.instant(day + 1, 0);
        out.extend([start, end]);
        match self {
            Self::UsStock => {
                out.extend([
                    Grid::UsExtended.day_open_ms(day),
                    Grid::UsEquities.day_open_ms(day),
                    Grid::UsEquities.day_close_ms(day),
                    Grid::UsExtended.day_close_ms(day),
                    Grid::Us24h.day_open_ms(day + 1),
                ]);
            }
            Self::Regular(grid) if grid.is_forex_day() => {
                for date in [day, day + 1] {
                    let open = forex::day_open_ms(date) + grid.session_open_ms();
                    for &(left, right) in grid.session_windows() {
                        out.extend([open + left, open + right]);
                    }
                }
            }
            Self::Regular(grid) => out.extend([grid.day_open_ms(day), grid.day_close_ms(day)]),
            Self::Exchange(s) => out.extend(s.boundaries().map(|t| self.instant(day, t))),
            Self::Continuous => {}
        }
        out.retain(|&t| start <= t && t <= end);
        out.sort_unstable();
        out.dedup();
    }

    pub fn timeline(self, now_ms: i64) -> Timeline {
        let today = self.local_ms(now_ms).div_euclid(DAY_MS);
        let mut edges = Vec::with_capacity(12);
        self.edges(today, &mut edges);
        let mut spans: Vec<Span> = Vec::with_capacity(5);
        for edge in edges.windows(2) {
            let phase = self.phase(edge[0]);
            if let Some(last) = spans.last_mut()
                && last.phase == phase
            {
                last.end_ms = edge[1];
            } else {
                spans.push(Span {
                    start_ms: edge[0],
                    end_ms: edge[1],
                    phase,
                });
            }
        }
        let mut next = spans
            .iter()
            .find(|s| s.start_ms > now_ms)
            .map(|s| (s.start_ms, s.phase));
        if next.is_none() && self != Self::Continuous {
            let current = self.phase(now_ms);
            for day in today + 1..=today + 10 {
                self.edges(day, &mut edges);
                next = edges
                    .iter()
                    .map(|&at| (at, self.phase(at)))
                    .find(|&(_, phase)| phase != current);
                if next.is_some() {
                    break;
                }
            }
        }
        Timeline {
            spans,
            noon_ms: self.instant(today, DAY_MS / 2),
            next,
        }
    }
}

#[cfg(test)]
mod tests;
