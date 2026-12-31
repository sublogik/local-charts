//! The economic calendar's requests; [`local_charts_calendar::biquote`] reads the answers, and
//! [`local_charts_calendar::faireconomy`] supplies cached keyless fallback values for missing
//! `forecast`/`prior` fields on current/next-week releases. Through `service::net`, so the proxy
//! setting applies.

#[cfg(test)]
mod tests;

pub mod bls;

use crate::service::net::http::{self, Retry};
use local_charts_calendar::{Country, EconomicEvent, Error, biquote, faireconomy, week};
use local_charts_market_core::lock::lock;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const DAY_MS: i64 = 86_400_000;
/// How long a fetched FairEconomy week is reused, so 1-minute post-release polls never spam it.
const FALLBACK_TTL: Duration = Duration::from_secs(20 * 60);
/// Base backoff after a FairEconomy error or 429; doubles up to [`MAX_BACKOFF`].
const BASE_BACKOFF: Duration = Duration::from_secs(5 * 60);
const MAX_BACKOFF: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
struct CachedFeed {
    entries: Arc<Vec<faireconomy::Entry>>,
    fetched_at: Option<Instant>,
    next_try_at: Option<Instant>,
    failures: u32,
}

impl CachedFeed {
    fn get_or_fetch(
        &mut self,
        url: &str,
        now: Instant,
        fetch: &dyn Fn(&str) -> Result<String, Error>,
    ) -> Arc<Vec<faireconomy::Entry>> {
        if self
            .fetched_at
            .is_some_and(|at| now.saturating_duration_since(at) < FALLBACK_TTL)
        {
            return Arc::clone(&self.entries);
        }
        if self.next_try_at.is_some_and(|until| now < until) {
            return Arc::clone(&self.entries);
        }
        match fetch(url).and_then(|body| faireconomy::parse(&body)) {
            Ok(entries) => {
                self.entries = Arc::new(entries);
                self.fetched_at = Some(now);
                self.next_try_at = None;
                self.failures = 0;
            }
            Err(_) => {
                self.failures = self.failures.saturating_add(1);
                let mult = 1u32.checked_shl(self.failures.saturating_sub(1).min(4)).unwrap_or(16);
                let backoff = BASE_BACKOFF.saturating_mul(mult).min(MAX_BACKOFF);
                self.next_try_at = Some(now + backoff);
            }
        }
        Arc::clone(&self.entries)
    }
}

#[derive(Default)]
struct FallbackCache {
    this_week: CachedFeed,
    next_week: CachedFeed,
}

impl FallbackCache {
    /// Fills strictly missing `forecast` and `prior` fields on `events` when any event with a
    /// missing figure overlaps the current or next calendar week relative to `now_ms`.
    fn enrich(
        &mut self,
        events: &mut [EconomicEvent],
        now_ms: i64,
        now: Instant,
        fetch: &dyn Fn(&str) -> Result<String, Error>,
    ) {
        let today = now_ms.div_euclid(DAY_MS);
        let this_monday = week::monday_of(today);
        // FairEconomy weeks run Sunday–Saturday US Eastern while biquote weeks run Monday–Sunday
        // UTC; include a 2-day margin on the start of this week so Sunday releases are covered.
        let this_range = (this_monday - 2)..=(this_monday + 7);
        let next_range = (this_monday + 5)..=(this_monday + 14);

        let mut need_this = false;
        let mut need_next = false;
        for event in events.iter() {
            if !event.exact_time || (event.forecast.is_some() && event.prior.is_some()) {
                continue;
            }
            let day = event.at_ms.div_euclid(DAY_MS);
            if this_range.contains(&day) {
                need_this = true;
            }
            if next_range.contains(&day) {
                need_next = true;
            }
            if need_this && need_next {
                break;
            }
        }

        if need_this {
            let entries = self
                .this_week
                .get_or_fetch(faireconomy::THIS_WEEK_URL, now, fetch);
            faireconomy::fill_missing(events, &entries);
        }
        if need_next {
            let entries = self
                .next_week
                .get_or_fetch(faireconomy::NEXT_WEEK_URL, now, fetch);
            faireconomy::fill_missing(events, &entries);
        }
    }
}

static FALLBACK: LazyLock<Mutex<FallbackCache>> = LazyLock::new(Mutex::default);

fn get(url: &str) -> Result<String, Error> {
    http::get_text(url, &[], Retry::Transient).map_err(|error| Error::Fetch(error.to_string()))
}

fn get_soft(url: &str) -> Result<String, Error> {
    http::get_text(url, &[], Retry::Never).map_err(|error| Error::Fetch(error.to_string()))
}

fn enrich_missing(events: &mut [EconomicEvent], now_ms: i64) {
    lock(&FALLBACK).enrich(events, now_ms, Instant::now(), &get_soft);
}

/// Every important release of the provider's window around `now_ms`, oldest first.
pub fn fetch(now_ms: i64) -> Result<Vec<EconomicEvent>, Error> {
    let mut events = biquote::fetch(now_ms, &get)?;
    enrich_missing(&mut events, now_ms);
    Ok(events)
}

/// Every release of the week from `monday` (a day counted from 1970), whatever its rating.
pub fn fetch_week(monday: i64) -> Result<Vec<EconomicEvent>, Error> {
    let mut events = biquote::fetch_week(monday, &get)?;
    enrich_missing(&mut events, crate::clock::now_ms());
    Ok(events)
}

/// Every release from day `first` to day `last` (counted from 1970), the important ones only with
/// `high_only`. No further page is asked for once `abandoned` says nobody waits for the answer.
pub fn fetch_range(
    first: i64,
    last: i64,
    high_only: bool,
    abandoned: &dyn Fn() -> bool,
) -> Result<Vec<EconomicEvent>, Error> {
    let mut events = biquote::fetch_range(first, last, high_only, &|url| {
        if abandoned() {
            return Err(Error::Fetch("the request was given up".to_owned()));
        }
        get(url)
    })?;
    if !abandoned() {
        enrich_missing(&mut events, crate::clock::now_ms());
    }
    Ok(events)
}

/// The economies the calendar carries, by name.
pub fn fetch_countries() -> Result<Vec<Country>, Error> {
    biquote::fetch_countries(&get)
}
