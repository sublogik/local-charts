//! What Twelve Data answers to and in, whatever the request: the key, the host, the budget of
//! credits the key's plan allows and what the HTTP statuses mean.

use super::TwelveData;
use crate::error::{ErrorKind, ProviderError, Statuses};
use crate::ports::http::{Http, Pace, Request, Retry};
use crate::venue::ticker::{json, number};
use local_charts_market_core::DataSource;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

const BASE_URL: &str = "https://api.twelvedata.com";

/// What the free plan allows a minute, until the plan says otherwise.
pub(super) const FREE_PER_MINUTE: u16 = 8;

/// A request that names a market (candles, prices): 400 is a symbol it does not know, 401 a key
/// it does not accept, 403 a market the key's plan does not include.
pub(super) const MARKET_STATUSES: Statuses = &[
    (400, ErrorKind::UnknownSymbol),
    (401, ErrorKind::Unauthorized),
    (403, ErrorKind::Unauthorized),
    (404, ErrorKind::UnknownSymbol),
];

/// A request that names none (the lists, the plan).
pub(super) const LIST_STATUSES: Statuses = &[
    (401, ErrorKind::Unauthorized),
    (403, ErrorKind::Unauthorized),
];

/// Twelve Data's API over the venue's `Http`.
#[derive(Clone)]
pub(super) struct Api {
    http: Arc<dyn Http>,
    /// What the key's plan lets this app spend of its credits a minute (three quarters of it, the
    /// rest being left to what else the key does), read once a key is first used.
    per_minute: Arc<AtomicU16>,
}

impl Api {
    pub fn new(http: Arc<dyn Http>) -> Self {
        Self {
            http,
            per_minute: Arc::new(AtomicU16::new(budget_of(FREE_PER_MINUTE))),
        }
    }

    /// The schedule requests keep to.
    pub fn pace(&self) -> Pace {
        Pace::TwelveData {
            per_minute: self.per_minute.load(Ordering::Relaxed),
        }
    }

    /// The answer to `path` (with its query), signed with `key` in the header, so it is in no
    /// address a log or a cache could keep.
    pub fn get(
        &self,
        key: &str,
        path: &str,
        statuses: Statuses,
        retry: Retry,
    ) -> Result<String, ProviderError> {
        let url = format!("{BASE_URL}{path}");
        let authorization = format!("apikey {key}");
        let headers = [("Authorization", authorization.as_str())];
        let request = Request::get(&url)
            .headers(&headers)
            .statuses(statuses)
            .retry(retry)
            .paced(self.pace());
        let body = self.http.fetch(DataSource::TwelveData, &request)?;
        refusal(&body)?;
        Ok(body)
    }

    pub(super) fn reset_plan(&self) {
        self.per_minute
            .store(budget_of(FREE_PER_MINUTE), Ordering::Relaxed);
    }

    pub(super) fn set_plan(&self, limit: u16) {
        self.per_minute.store(budget_of(limit), Ordering::Relaxed);
    }

    /// The plan the key is on: what it allows a minute, read from `/api_usage`.
    pub fn read_plan(&self, key: &str) -> Result<u16, ProviderError> {
        let body = self.get(key, "/api_usage", LIST_STATUSES, Retry::Never)?;
        let value = json(DataSource::TwelveData, &body)?;
        let limit = number(value.get("plan_limit"))
            .filter(|limit| limit.is_finite() && *limit >= 1.0)
            .ok_or_else(|| {
                ProviderError::new(
                    DataSource::TwelveData,
                    ErrorKind::Malformed("plan_limit".to_owned()),
                )
            })?;
        Ok(limit.min(f64::from(u16::MAX)) as u16)
    }
}

/// What this app spends of a minute's `limit`: three quarters, and at least one.
fn budget_of(limit: u16) -> u16 {
    (limit / 4 * 3).max(limit.min(3)).max(1)
}

/// An answer that is an error under a good status: Twelve Data tells some refusals in the body
/// (`{"code":400,"message":"…","status":"error"}`), a batch's among its markets.
pub(super) fn refusal(body: &str) -> Result<(), ProviderError> {
    // Most answers are long and good: only a body that is one short object is looked into.
    if !body.trim_start().starts_with('{') || !body.contains("\"status\":\"error\"") {
        return Ok(());
    }
    let value = json(DataSource::TwelveData, body)?;
    if value.get("status").and_then(|status| status.as_str()) != Some("error") {
        return Ok(());
    }
    Err(error_of(&value))
}

/// The failure an error object tells of: by its code where that says what is wrong, else in the
/// words Twelve Data gave.
pub(super) fn error_of(value: &serde_json::Value) -> ProviderError {
    let kind = match value.get("code").and_then(serde_json::Value::as_u64) {
        Some(400 | 404) => ErrorKind::UnknownSymbol,
        Some(401 | 403) => ErrorKind::Unauthorized,
        Some(429) => ErrorKind::RateLimited,
        _ => {
            let message = value.get("message").and_then(serde_json::Value::as_str);
            return ProviderError::refused_because(DataSource::TwelveData, message);
        }
    };
    ProviderError::new(DataSource::TwelveData, kind)
}

impl TwelveData {
    /// The saved key, looked up once per answer: what is fetched next is fetched with it. The
    /// plan is read with the first use of a key, so that the budget is the plan's.
    pub(super) fn key(&self) -> Result<String, ProviderError> {
        let key = self.credentials.twelvedata().ok_or(ProviderError::new(
            DataSource::TwelveData,
            ErrorKind::MissingKey,
        ))?;
        let _ = self.read_plan_for(&key, false);
        Ok(key)
    }
}

/// `id` (`EUR/USD`, `BRK.B`) as it may go into an address: letters, digits, the slash, the dot
/// and the dash are all a market's id has. Anything else is no market.
pub(super) fn symbol(id: &str) -> Result<String, ProviderError> {
    let plain = id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-'));
    if !plain || id.is_empty() {
        return Err(ProviderError::new(
            DataSource::TwelveData,
            ErrorKind::UnknownSymbol,
        ));
    }
    Ok(id.replace('/', "%2F"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_d2_a_waiter_for_the_previous_plan_cannot_reclaim_it_after_a_switch() {
        use crate::ports::clock::Clock;
        use crate::ports::fakes::Rig;
        use crate::ports::http::{Answer, Error};
        use local_charts_market_core::lock::lock;
        use std::sync::{Mutex, mpsc};
        use std::time::Duration;

        struct Signal(mpsc::Sender<()>);
        impl Clock for Signal {
            fn now_ms(&self) -> i64 {
                let _ = self.0.send(());
                1_000
            }
        }

        struct Plans {
            started: mpsc::Sender<()>,
            release: Mutex<Option<mpsc::Receiver<()>>>,
        }
        impl Http for Plans {
            fn get(&self, request: &Request<'_>) -> Result<String, Error> {
                assert!(request.url.ends_with("/api_usage"));
                if request
                    .headers
                    .contains(&("Authorization", "apikey synthetic-old"))
                {
                    let held = lock(&self.release).take();
                    if let Some(wait) = held {
                        self.started.send(()).unwrap();
                        wait.recv_timeout(Duration::from_secs(15)).unwrap();
                    }
                    Ok(r#"{"plan_limit":8}"#.to_owned())
                } else {
                    Ok(r#"{"plan_limit":56}"#.to_owned())
                }
            }

            fn get_raw(&self, _: &Request<'_>) -> Result<Answer, Error> {
                unreachable!()
            }

            fn post_json(&self, _: &Request<'_>, _: &str) -> Result<Answer, Error> {
                unreachable!()
            }
        }

        let rig = Rig::new();
        let mut context = rig.context();
        let (tick, sampled) = mpsc::channel();
        let (started, waiting) = mpsc::channel();
        let (release, held) = mpsc::channel();
        context.clock = Arc::new(Signal(tick));
        context.http = Arc::new(Plans {
            started,
            release: Mutex::new(Some(held)),
        });
        let venue = TwelveData::new(&context);
        rig.credentials.save_twelvedata("synthetic-old");
        std::thread::scope(|scope| {
            scope.spawn(|| venue.key().unwrap());
            waiting.recv_timeout(Duration::from_secs(10)).unwrap();
            while sampled.try_recv().is_ok() {}
            scope.spawn(|| venue.key().unwrap());
            // The clock is sampled inside the plan lock; the switch can take it only
            // after the second request has become a waiter on the old generation.
            sampled.recv_timeout(Duration::from_secs(10)).unwrap();
            rig.credentials.save_twelvedata("synthetic-new");
            venue.test_connection().unwrap();
            release.send(()).unwrap();
        });
        // Reading venue.key() again here would mask the old waiter's overwrite.
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(56)
            }
        );
    }

    #[test]
    fn test_connection_does_not_report_ok_when_switched_away_from_a_bad_key() {
        use crate::ports::clock::Clock;
        use crate::ports::fakes::Rig;
        use crate::ports::http::{Answer, Error};
        use local_charts_market_core::lock::lock;
        use std::sync::{Mutex, mpsc};
        use std::time::Duration;

        struct Signal(mpsc::Sender<()>);
        impl Clock for Signal {
            fn now_ms(&self) -> i64 {
                let _ = self.0.send(());
                1_000
            }
        }

        struct BadPlans {
            started: mpsc::Sender<()>,
            release: Mutex<Option<mpsc::Receiver<()>>>,
        }
        impl Http for BadPlans {
            fn get(&self, request: &Request<'_>) -> Result<String, Error> {
                assert!(request.url.ends_with("/api_usage"));
                if request.headers.contains(&("Authorization", "apikey bad-1")) {
                    let held = lock(&self.release).take();
                    if let Some(wait) = held {
                        self.started.send(()).unwrap();
                        wait.recv_timeout(Duration::from_secs(15)).unwrap();
                    }
                    return Err(Error::Status(401));
                }
                Ok(r#"{"plan_limit":56}"#.to_owned())
            }
            fn get_raw(&self, _: &Request<'_>) -> Result<Answer, Error> {
                unreachable!()
            }
            fn post_json(&self, _: &Request<'_>, _: &str) -> Result<Answer, Error> {
                unreachable!()
            }
        }

        let rig = Rig::new();
        let mut context = rig.context();
        let (tick, sampled) = mpsc::channel();
        let (started, waiting) = mpsc::channel();
        let (release, held) = mpsc::channel();
        context.clock = Arc::new(Signal(tick));
        context.http = Arc::new(BadPlans {
            started,
            release: Mutex::new(Some(held)),
        });
        let venue = TwelveData::new(&context);
        rig.credentials.save_twelvedata("bad-1");
        let check = std::thread::scope(|scope| {
            scope.spawn(|| venue.key().ok());
            waiting.recv_timeout(Duration::from_secs(10)).unwrap();
            while sampled.try_recv().is_ok() {}
            let handle = scope.spawn(|| venue.test_connection());
            sampled.recv_timeout(Duration::from_secs(10)).unwrap();
            rig.credentials.save_twelvedata("good-2");
            venue.key().unwrap();
            release.send(()).unwrap();
            handle.join().unwrap()
        });
        assert!(
            check.is_err(),
            "test_connection for bad-1 falsely succeeded after key switch"
        );
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(56)
            }
        );
    }

    #[test]
    fn stale_key_reader_cannot_clobber_newer_keys_plan() {
        use crate::ports::fakes::Rig;
        use crate::ports::http::{Answer, Error};

        struct Plans;
        impl Http for Plans {
            fn get(&self, request: &Request<'_>) -> Result<String, Error> {
                if request
                    .headers
                    .contains(&("Authorization", "apikey old-free"))
                {
                    Ok(r#"{"plan_limit":8}"#.to_owned())
                } else {
                    Ok(r#"{"plan_limit":56}"#.to_owned())
                }
            }
            fn get_raw(&self, _: &Request<'_>) -> Result<Answer, Error> {
                unreachable!()
            }
            fn post_json(&self, _: &Request<'_>, _: &str) -> Result<Answer, Error> {
                unreachable!()
            }
        }

        let rig = Rig::new();
        let mut context = rig.context();
        context.http = Arc::new(Plans);
        let venue = TwelveData::new(&context);
        rig.credentials.save_twelvedata("new-paid");
        venue.test_connection().unwrap();
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(56)
            }
        );
        venue.read_plan_for("old-free", false).unwrap();
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(56)
            }
        );
    }

    #[test]
    fn lane_d_a_late_plan_response_cannot_replace_the_current_budget() {
        use crate::ports::fakes::Rig;
        use crate::ports::http::{Answer, Error};
        use local_charts_market_core::lock::lock;
        use std::sync::{Mutex, mpsc};
        use std::time::Duration;

        struct Plans {
            started: mpsc::Sender<()>,
            release: Mutex<Option<mpsc::Receiver<()>>>,
        }

        impl Http for Plans {
            fn get(&self, request: &Request<'_>) -> Result<String, Error> {
                assert!(request.url.ends_with("/api_usage"));
                let first = lock(&self.release).take();
                if let Some(wait) = first {
                    self.started.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(15)).unwrap();
                    Ok(r#"{"plan_limit":8}"#.to_owned())
                } else {
                    Ok(r#"{"plan_limit":56}"#.to_owned())
                }
            }

            fn get_raw(&self, _: &Request<'_>) -> Result<Answer, Error> {
                unreachable!()
            }

            fn post_json(&self, _: &Request<'_>, _: &str) -> Result<Answer, Error> {
                unreachable!()
            }
        }

        let rig = Rig::new();
        let mut context = rig.context();
        let (started, waiting) = mpsc::channel();
        let (release, held) = mpsc::channel();
        context.http = Arc::new(Plans {
            started,
            release: Mutex::new(Some(held)),
        });
        let venue = TwelveData::new(&context);
        rig.credentials.save_twelvedata("synthetic-first");
        std::thread::scope(|scope| {
            scope.spawn(|| venue.key().unwrap());
            waiting.recv_timeout(Duration::from_secs(10)).unwrap();
            rig.credentials.save_twelvedata("synthetic-second");
            let (done, completed) = mpsc::channel();
            let current = &venue;
            scope.spawn(move || {
                current.test_connection().unwrap();
                let _ = done.send(());
            });
            // Concurrent probes finish in reverse order. Also permit a provider
            // that serializes its probes, releasing the first so it can advance.
            let _ = completed.recv_timeout(Duration::from_secs(3));
            release.send(()).unwrap();
        });
        assert_eq!(venue.key().unwrap(), "synthetic-second");
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(56)
            }
        );
    }

    #[test]
    fn lane_d_a_usage_response_without_a_limit_is_retried() {
        use crate::ports::fakes::Rig;
        let rig = Rig::new();
        rig.credentials.save_twelvedata("synthetic");
        rig.http.on("/api_usage", "{}");
        let venue = TwelveData::new(&rig.context());
        venue.key().unwrap();
        rig.clock.advance(std::time::Duration::from_secs(61));
        rig.http.on("/api_usage", r#"{"plan_limit":56}"#);
        venue.key().unwrap();
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(56)
            }
        );
    }

    #[test]
    fn three_quarters_of_a_plans_minute_is_spent() {
        assert_eq!(budget_of(8), 6);
        assert_eq!(budget_of(55), 39);
        assert_eq!(budget_of(1), 1);
        assert_eq!(budget_of(2), 2);
    }

    #[test]
    fn a_refusal_in_a_good_answer_is_read_by_its_code() {
        let body = r#"{"code":429,"message":"You have run out of API credits","status":"error"}"#;
        assert_eq!(refusal(body).unwrap_err().kind, ErrorKind::RateLimited);
        assert!(refusal(r#"{"values":[],"status":"ok"}"#).is_ok());
        assert!(refusal("[]").is_ok());
    }

    #[test]
    fn a_market_goes_into_an_address_or_is_none() {
        assert_eq!(symbol("EUR/USD").unwrap(), "EUR%2FUSD");
        assert_eq!(symbol("BRK.B").unwrap(), "BRK.B");
        assert!(symbol("A&B").is_err());
        assert!(symbol("").is_err());
    }

    #[test]
    fn lane_d4_failed_forced_refresh_does_not_make_the_prior_limit_permanent() {
        use crate::ports::fakes::Rig;
        let rig = Rig::new();
        rig.credentials.save_twelvedata("synthetic");
        rig.http
            .on("/api_usage", r#"{"plan_limit":56}"#)
            .on("/api_usage", "{}")
            .on("/api_usage", r#"{"plan_limit":8}"#);
        let venue = TwelveData::new(&rig.context());
        venue.key().unwrap();
        assert_eq!(venue.api.pace(), Pace::TwelveData { per_minute: 42 });
        assert!(venue.test_connection().is_err());
        rig.clock.advance(std::time::Duration::from_secs(61));
        venue.key().unwrap();
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData { per_minute: 6 },
            "the failed refresh's retry timer expired but ok_for_key still bypassed the probe"
        );
    }

    #[test]
    fn plan_limit_retries_after_failure_and_refreshes_when_key_changes() {
        use crate::ports::fakes::Rig;
        let rig = Rig::new();
        rig.credentials.save_twelvedata("free-key");
        let venue = TwelveData::new(&rig.context());
        // First call fails (/api_usage not registered), leaving pace at free budget (6).
        let _ = venue.key().unwrap();
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(FREE_PER_MINUTE)
            }
        );
        // Once the retry cooldown passes, a transient error must not pin a paid key at 6 req/min.
        rig.clock.advance(std::time::Duration::from_secs(61));
        rig.http.on("/api_usage", r#"{"plan_limit":55}"#);
        let _ = venue.key().unwrap();
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(55)
            }
        );
        // Switching keys immediately resets and re-probes the new key's plan.
        rig.credentials.save_twelvedata("free-again");
        rig.http.on("/api_usage", r#"{"plan_limit":8}"#);
        let _ = venue.key().unwrap();
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(8)
            }
        );
    }

    #[test]
    fn concurrent_plan_probes_for_the_same_key_share_one_request() {
        use crate::ports::fakes::Rig;
        use crate::ports::http::{Answer, Error};
        use std::sync::atomic::AtomicUsize;
        use std::sync::{Mutex, mpsc};
        use std::time::Duration;

        struct Counting {
            calls: AtomicUsize,
            started: mpsc::Sender<()>,
            release: Mutex<Option<mpsc::Receiver<()>>>,
        }

        impl Http for Counting {
            fn get(&self, request: &Request<'_>) -> Result<String, Error> {
                assert!(request.url.ends_with("/api_usage"));
                self.calls.fetch_add(1, Ordering::AcqRel);
                let _ = self.started.send(());
                if let Some(wait) = local_charts_market_core::lock::lock(&self.release).take() {
                    wait.recv_timeout(Duration::from_secs(10)).unwrap();
                }
                Ok(r#"{"plan_limit":56}"#.to_owned())
            }

            fn get_raw(&self, _: &Request<'_>) -> Result<Answer, Error> {
                unreachable!()
            }

            fn post_json(&self, _: &Request<'_>, _: &str) -> Result<Answer, Error> {
                unreachable!()
            }
        }

        let rig = Rig::new();
        let mut context = rig.context();
        let (started, waiting) = mpsc::channel();
        let (release, held) = mpsc::channel();
        let http = Arc::new(Counting {
            calls: AtomicUsize::new(0),
            started,
            release: Mutex::new(Some(held)),
        });
        context.http = http.clone();
        let venue = TwelveData::new(&context);
        rig.credentials.save_twelvedata("same-key");
        std::thread::scope(|scope| {
            let first = scope.spawn(|| venue.key().unwrap());
            waiting.recv_timeout(Duration::from_secs(10)).unwrap();
            let second = scope.spawn(|| venue.key().unwrap());
            // Give the second thread a chance to hit the single-flight wait.
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(http.calls.load(Ordering::Acquire), 1);
            release.send(()).unwrap();
            assert_eq!(first.join().unwrap(), "same-key");
            assert_eq!(second.join().unwrap(), "same-key");
        });
        assert_eq!(http.calls.load(Ordering::Acquire), 1);
        assert_eq!(
            venue.api.pace(),
            Pace::TwelveData {
                per_minute: budget_of(56)
            }
        );
    }
}
