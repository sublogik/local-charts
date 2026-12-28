//! One shared history allowance across charts, backfill, studies and watchlists.
//! The Gateway adapter only requests minute or larger bars. Different charts
//! may start together after idle. Keep sustained traffic at the original rate.
//! https://www.interactivebrokers.com/docs/tws-api/doc/md/market-data-limitations

use local_charts_market_core::{Timeframe, lock::lock};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One eight-chart layout plus four immediate switches or accompanying studies.
/// Calls still go through the connection's shared line and refusal limits.
const BURST: u32 = 12;
const SPACING: Duration = Duration::from_millis(450);
const CONTRACT_WINDOW: Duration = Duration::from_secs(2);
// Large bars only. A three-interval layout with monthly studies uses seven
// windows. Limit each interval to five and the whole contract to eight.
const CONTRACT_MAX: usize = 8;
const INTERVAL_MAX: usize = 5;
/// A distinct older page can follow the current page promptly. Give sibling
/// studies time to coalesce their largest windows before sending a request.
const PAGE_SPACING: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct Pacing(Mutex<History>);

#[derive(Default)]
struct History {
    /// Cost one SPACING per send. Once idle, unused credit stops at BURST.
    refilled: Option<Instant>,
    recent: Vec<(String, Timeframe, Option<i64>, Instant)>,
}

impl History {
    fn admit(
        &mut self,
        ticker: &str,
        length: Timeframe,
        end: Option<i64>,
        now: Instant,
    ) -> Result<(), Duration> {
        self.recent
            .retain(|(_, _, _, at)| now.duration_since(*at) < CONTRACT_WINDOW);
        let mut wait = self.refilled.map_or(Duration::ZERO, |end| {
            end.saturating_duration_since(now)
                .saturating_sub(SPACING * (BURST - 1))
        });
        // Several timeframes of one ticker are common. Let them open together,
        // but limit any one contract even if requests alternate feeds or intervals.
        let mut count = 0;
        let mut same_interval = 0;
        for (key, tf, previous, at) in self.recent.iter().rev() {
            if key == ticker {
                count += 1;
                if *tf == length {
                    same_interval += 1;
                    if same_interval == INTERVAL_MAX {
                        wait = wait.max(CONTRACT_WINDOW.saturating_sub(now.duration_since(*at)));
                    }
                    wait = wait.max(
                        if *previous == end {
                            SPACING
                        } else {
                            PAGE_SPACING
                        }
                        .saturating_sub(now.duration_since(*at)),
                    );
                }
                if count == CONTRACT_MAX {
                    wait = wait.max(CONTRACT_WINDOW.saturating_sub(now.duration_since(*at)));
                    break;
                }
            }
        }
        if !wait.is_zero() {
            return Err(wait);
        }
        self.refilled = Some(self.refilled.unwrap_or(now).max(now) + SPACING);
        self.recent.push((ticker.to_owned(), length, end, now));
        Ok(())
    }
}

impl Pacing {
    pub(super) fn wait(&self, ticker: &str, length: Timeframe, end: Option<i64>) {
        #[cfg(test)]
        let queued = Instant::now();
        loop {
            // Sleep outside the mutex so a page for one repeated contract
            // cannot hold up an unrelated chart.
            let result = lock(&self.0).admit(ticker, length, end, Instant::now());
            match result {
                Ok(()) => {
                    #[cfg(test)]
                    if std::env::var_os("LOCAL_CHARTS_TRACE_PACING").is_some() {
                        eprintln!("held {:.0?} {ticker} {}", queued.elapsed(), length.label());
                    }
                    return;
                }
                Err(wait) => std::thread::sleep(wait),
            }
        }
    }
}

/// Where the time of a live measurement went, printed when `LOCAL_CHARTS_TRACE_PACING` is set.
#[cfg(test)]
pub(super) fn trace(
    what: &str,
    request: &local_charts_market::ports::gateway::BarsRequest<'_>,
    took: Duration,
) {
    if std::env::var_os("LOCAL_CHARTS_TRACE_PACING").is_some() {
        eprintln!(
            "{what} {took:.0?} {} {} {:?} x{} older={}",
            request.ticker,
            request.length.label(),
            request.feed,
            request.count,
            request.before_ms.is_some()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DAILY: Timeframe = Timeframe::DAY_1;

    #[test]
    fn a_layout_shares_one_bounded_burst_then_returns_to_the_existing_budget() {
        let mut pace = History::default();
        let start = Instant::now();
        for n in 0..BURST {
            pace.admit(&n.to_string(), DAILY, None, start).unwrap();
        }
        assert_eq!(pace.admit("more", DAILY, None, start), Err(SPACING));
        pace.admit("more", DAILY, None, start + SPACING).unwrap();
        for n in 2..=50 {
            let now = start + n * SPACING;
            let key = format!("next{n}");
            assert_eq!(
                pace.admit(&key, DAILY, None, now - Duration::from_millis(1)),
                Err(Duration::from_millis(1))
            );
            pace.admit(&key, DAILY, None, now).unwrap();
        }
        let idle = start + Duration::from_secs(120);
        for n in 0..BURST {
            pace.admit(&n.to_string(), DAILY, None, idle).unwrap();
        }
        assert_eq!(pace.recent.len(), BURST as usize);
    }

    #[test]
    fn paging_back_leaves_room_for_siblings_and_repeating_the_page_still_waits() {
        let mut pace = History::default();
        let start = Instant::now();
        pace.admit("AAPL", DAILY, None, start).unwrap();
        assert_eq!(
            pace.admit("AAPL", DAILY, Some(11), start),
            Err(PAGE_SPACING)
        );
        let next = start + PAGE_SPACING;
        pace.admit("AAPL", DAILY, Some(11), next).unwrap();
        assert_eq!(pace.admit("AAPL", DAILY, Some(11), next), Err(SPACING));
        pace.admit("AAPL", DAILY, Some(10), next + PAGE_SPACING)
            .unwrap();
    }

    #[test]
    fn repeated_requests_wait_but_another_interval_or_symbol_can_pass() {
        let mut pace = History::default();
        let start = Instant::now();
        pace.admit("AAPL", DAILY, None, start).unwrap();
        assert_eq!(pace.admit("AAPL", DAILY, None, start), Err(SPACING));
        for tf in [
            Timeframe::MINUTE_1,
            Timeframe::MINUTE_5,
            Timeframe::MINUTE_15,
            Timeframe::MINUTE_30,
        ] {
            pace.admit("AAPL", tf, None, start).unwrap();
        }
        for n in 1..=3 {
            pace.admit("AAPL", DAILY, Some(n), start + PAGE_SPACING * n as u32)
                .unwrap();
        }
        pace.admit("MSFT", DAILY, None, start + SPACING).unwrap();
        assert_eq!(
            pace.admit("AAPL", DAILY, None, start + SPACING),
            Err(CONTRACT_WINDOW - SPACING)
        );
        pace.admit("AAPL", DAILY, None, start + CONTRACT_WINDOW)
            .unwrap();
    }

    #[test]
    fn deep_backfills_cannot_burst_past_one_interval_budget() {
        let mut pace = History::default();
        let start = Instant::now();
        for n in 0..INTERVAL_MAX {
            pace.admit(
                "SPY",
                DAILY,
                Some(100 - n as i64),
                start + PAGE_SPACING * n as u32,
            )
            .unwrap();
        }
        let elapsed = PAGE_SPACING * INTERVAL_MAX as u32;
        assert_eq!(
            pace.admit("SPY", DAILY, Some(55), start + elapsed),
            Err(CONTRACT_WINDOW - elapsed)
        );
        pace.admit("SPY", DAILY, Some(55), start + CONTRACT_WINDOW)
            .unwrap();
    }
}
