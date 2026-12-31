//! Cached keyless transport for U.S. Bureau of Labor Statistics (BLS) Public Data API v1
//! release breakdowns. Routes through `service::net::http` so proxy and DNS settings apply, with
//! `Retry::Never`, 60-minute normal TTL, 5-minute post-release TTL, and exponential backoff on
//! errors or daily v1 rate limits.

use crate::service::net::http;
use local_charts_calendar::EconomicEvent;
use local_charts_calendar::bls::{self, BlsBreakdown, BlsError, BlsReport};
use local_charts_market_core::calendar::civil_from_days;
use std::sync::Arc;

const DAY_MS: i64 = 86_400_000;
/// Maximum BLS JSON response size (at most 11 monthly series over 3 years is < 100 KB).
const MAX_BODY_BYTES: u64 = 2 * 1024 * 1024;

/// Normal cache TTL between monthly releases (60 minutes).
pub const NORMAL_TTL_MS: i64 = 60 * 60 * 1_000;
/// Shorter cache TTL immediately after a scheduled BLS release drops (5 minutes).
pub const POST_RELEASE_TTL_MS: i64 = 5 * 60 * 1_000;
/// How long after a matching US BLS release we use [`POST_RELEASE_TTL_MS`] (45 minutes).
pub const POST_RELEASE_WINDOW_MS: i64 = 45 * 60 * 1_000;
/// Base backoff after a transient network or server error (2 minutes, doubles up to 30 minutes).
pub const BASE_ERROR_BACKOFF_MS: i64 = 2 * 60 * 1_000;
pub const MAX_ERROR_BACKOFF_MS: i64 = 30 * 60 * 1_000;
/// Base backoff after hitting BLS v1's daily IP threshold / HTTP 429 (30 minutes, up to 2 hours).
pub const BASE_RATE_LIMIT_BACKOFF_MS: i64 = 30 * 60 * 1_000;
pub const MAX_RATE_LIMIT_BACKOFF_MS: i64 = 120 * 60 * 1_000;
/// Minimum interval between user-triggered manual Refresh clicks for the same report.
pub const MIN_MANUAL_REFRESH_GAP_MS: i64 = 10 * 1_000;

/// Per-report cache and backoff state shared across windows by `CalendarHost`.
#[derive(Default)]
pub struct CacheEntry {
    pub data: Option<Arc<BlsBreakdown>>,
    pub error: Option<BlsError>,
    pub answered: bool,
    pub fetched_at_ms: Option<i64>,
    pub last_attempt_ms: Option<i64>,
    pub next_try_ms: i64,
    pub failures: u32,
}

impl CacheEntry {
    /// Whether this report should be fetched automatically at `now_ms`.
    pub fn is_due(&self, now_ms: i64, post_release: bool) -> bool {
        if now_ms < self.next_try_ms {
            return false;
        }
        match self.fetched_at_ms {
            Some(at) => {
                let ttl = if post_release {
                    POST_RELEASE_TTL_MS
                } else {
                    NORMAL_TTL_MS
                };
                now_ms.saturating_sub(at) >= ttl
            }
            None => true,
        }
    }

    /// Whether an explicit user click on Refresh is allowed (throttled to avoid spamming BLS).
    pub fn can_manual_refresh(&self, now_ms: i64) -> bool {
        self.last_attempt_ms
            .is_none_or(|at| now_ms.saturating_sub(at) >= MIN_MANUAL_REFRESH_GAP_MS)
    }

    /// Records the completion of a fetch attempt. Preserves previously cached data on failure.
    pub fn record(&mut self, result: Result<BlsBreakdown, BlsError>, now_ms: i64) {
        self.answered = true;
        self.last_attempt_ms = Some(now_ms);
        match result {
            Ok(breakdown) => {
                self.data = Some(Arc::new(breakdown));
                self.error = None;
                self.fetched_at_ms = Some(now_ms);
                self.next_try_ms = 0;
                self.failures = 0;
            }
            Err(error) => {
                self.failures = self.failures.saturating_add(1);
                let shift = self.failures.saturating_sub(1).min(4);
                let mult = 1_i64 << shift;
                let backoff = match &error {
                    BlsError::RateLimited => (BASE_RATE_LIMIT_BACKOFF_MS.saturating_mul(mult))
                        .min(MAX_RATE_LIMIT_BACKOFF_MS),
                    BlsError::Fetch(_) | BlsError::Unreadable => {
                        (BASE_ERROR_BACKOFF_MS.saturating_mul(mult)).min(MAX_ERROR_BACKOFF_MS)
                    }
                };
                self.next_try_ms = now_ms.saturating_add(backoff);
                self.error = Some(error);
            }
        }
    }

    /// Milliseconds until the next automatic refresh, if one is scheduled in the future.
    pub fn wait_ms(&self, now_ms: i64, post_release: bool) -> Option<u64> {
        let mut due = self.next_try_ms;
        if let Some(at) = self.fetched_at_ms {
            let ttl = if post_release {
                POST_RELEASE_TTL_MS
            } else {
                NORMAL_TTL_MS
            };
            due = due.max(at.saturating_add(ttl));
        }
        (due > now_ms).then_some((due - now_ms) as u64)
    }
}

/// Returns true when a matching U.S. BLS release in `events` published within the last
/// [`POST_RELEASE_WINDOW_MS`], triggering the shorter 5-minute refresh TTL.
pub fn in_post_release_window(events: &[EconomicEvent], report: BlsReport, now_ms: i64) -> bool {
    events.iter().any(|event| {
        event.exact_time
            && BlsReport::for_event(event) == Some(report)
            && event.at_ms <= now_ms
            && now_ms - event.at_ms <= POST_RELEASE_WINDOW_MS
    })
}

/// Fetches one BLS report family in a single keyless POST through `service::net::http`.
pub fn fetch(report: BlsReport, now_ms: i64) -> Result<BlsBreakdown, BlsError> {
    let (end_year, _, _) = civil_from_days(now_ms.div_euclid(DAY_MS));
    let body = report.request_body(end_year as i32);
    let raw = http::post_json_raw(bls::API_V1_URL, &[], &body, MAX_BODY_BYTES).map_err(|err| {
        match err {
            http::Error::Status(429) => BlsError::RateLimited,
            other => BlsError::Fetch(other.to_string()),
        }
    })?;
    if raw.status == 429 {
        return Err(BlsError::RateLimited);
    }
    if raw.status >= 400 {
        return Err(BlsError::Fetch(format!("HTTP {}", raw.status)));
    }
    bls::parse_response(report, &raw.body)
}
