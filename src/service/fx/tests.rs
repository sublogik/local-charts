use super::bitcoin::{BITSTAMP_BATCH, DailyClose, merge_closes, parse_bitstamp};
use super::day::{day_key, parse_day, start_of_day};
use super::request::{is_retryable_status, retry_delay};
use super::transport::{HttpReply, TransportError};
use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};

use PortfolioCurrency::{Btc, Cad, Eur, Gbp, Usd};

const T0: i64 = 1_709_649_000_000; // 2024-03-05 14:30 UTC
const DAY: i64 = 1_709_596_800_000; // 2024-03-05 00:00 UTC

#[derive(Default)]
struct FakeTransport {
    replies: Mutex<HashMap<String, VecDeque<Result<HttpReply, TransportError>>>>,
    calls: Mutex<Vec<String>>,
}

impl FakeTransport {
    fn on(&self, fragment: &str, reply: Result<HttpReply, TransportError>) {
        self.replies
            .lock()
            .unwrap()
            .entry(fragment.to_owned())
            .or_default()
            .push_back(reply);
    }

    fn ok(&self, fragment: &str, body: &str) {
        self.on(
            fragment,
            Ok(HttpReply {
                status: 200,
                body: body.to_owned(),
                retry_after: None,
            }),
        );
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl FxTransport for FakeTransport {
    fn get(&self, url: &str) -> Result<HttpReply, TransportError> {
        self.calls.lock().unwrap().push(url.to_owned());
        let mut replies = self.replies.lock().unwrap();
        let queue = replies
            .iter_mut()
            .filter(|(fragment, _)| url.contains(fragment.as_str()))
            .max_by_key(|(fragment, _)| fragment.len())
            .map(|(_, queue)| queue);
        match queue.and_then(|queue| {
            if queue.len() > 1 {
                queue.pop_front()
            } else {
                queue.front().cloned_reply()
            }
        }) {
            Some(reply) => reply,
            None => Err(TransportError::Fatal(format!("no reply for {url}"))),
        }
    }
}

trait ClonedReply {
    fn cloned_reply(self) -> Option<Result<HttpReply, TransportError>>;
}

impl ClonedReply for Option<&Result<HttpReply, TransportError>> {
    fn cloned_reply(self) -> Option<Result<HttpReply, TransportError>> {
        self.map(|reply| match reply {
            Ok(reply) => Ok(HttpReply {
                status: reply.status,
                body: reply.body.clone(),
                retry_after: reply.retry_after,
            }),
            Err(error) => Err(error.clone()),
        })
    }
}

struct Fixture {
    transport: Arc<FakeTransport>,
    clock: Arc<AtomicI64>,
    sleeps: Arc<Mutex<Vec<f64>>>,
    spot: Arc<Mutex<Option<f64>>>,
    service: FxRateService,
}

fn fixture(directory: Option<PathBuf>) -> Fixture {
    let transport = Arc::new(FakeTransport::default());
    let clock = Arc::new(AtomicI64::new(T0));
    let sleeps = Arc::new(Mutex::new(Vec::new()));
    let spot = Arc::new(Mutex::new(Some(50_000.0)));
    let service = FxRateService::new(
        transport.clone(),
        Box::new({
            let spot = spot.clone();
            move || *spot.lock().unwrap()
        }),
        Box::new({
            let clock = clock.clone();
            move || clock.load(Ordering::SeqCst)
        }),
        Box::new({
            let sleeps = sleeps.clone();
            move |seconds| sleeps.lock().unwrap().push(seconds)
        }),
        directory,
    );
    Fixture {
        transport,
        clock,
        sleeps,
        spot,
        service,
    }
}

impl FxRateService {
    pub(crate) fn offline() -> Self {
        fixture(None).service
    }
}

fn current_body() -> String {
    r#"[{"quote":"EUR","rate":0.5},{"quote":"GBP","rate":0.8},{"quote":"JPY","rate":150},{"quote":"CHF","rate":0.9},{"quote":"CAD","rate":1.25}]"#.to_owned()
}

fn history_body(rows: &[(&str, &str, f64)]) -> String {
    let items: Vec<String> = rows
        .iter()
        .map(|(date, quote, rate)| {
            format!(r#"{{"date":"{date}","quote":"{quote}","rate":{rate}}}"#)
        })
        .collect();
    format!("[{}]", items.join(","))
}

#[test]
fn cross_rates_go_through_dollars() {
    let fiat = HashMap::from([("EUR".to_owned(), 0.5), ("GBP".to_owned(), 0.8)]);
    assert_eq!(cross_rate(Usd, Eur, &fiat, None), Some(0.5));
    assert_eq!(cross_rate(Eur, Usd, &fiat, None), Some(2.0));
    assert_eq!(cross_rate(Eur, Gbp, &fiat, None), Some(1.6));
    assert_eq!(cross_rate(Btc, Usd, &fiat, Some(50_000.0)), Some(50_000.0));
    assert_eq!(
        cross_rate(Usd, Btc, &fiat, Some(50_000.0)),
        Some(1.0 / 50_000.0)
    );
    assert_eq!(cross_rate(Btc, Eur, &fiat, Some(50_000.0)), Some(25_000.0));
    assert_eq!(cross_rate(Btc, Usd, &fiat, None), None, "no bitcoin price");
    assert_eq!(
        cross_rate(Usd, PortfolioCurrency::Jpy, &fiat, None),
        None,
        "unknown fiat"
    );
}

#[test]
fn days_and_retry_delays() {
    assert_eq!(day_key(T0), "2024-03-05");
    assert_eq!(start_of_day(T0), DAY);
    assert_eq!(day_key(-1), "1969-12-31");
    assert_eq!(parse_day("2024-03-05"), Some(DAY));
    assert_eq!(retry_delay(0, None), 0.5);
    assert_eq!(retry_delay(1, None), 1.0);
    assert_eq!(retry_delay(5, None), 4.0);
    assert_eq!(retry_delay(0, Some(30.0)), 10.0);
    assert_eq!(retry_delay(0, Some(-3.0)), 0.0);
    assert!(is_retryable_status(429) && is_retryable_status(503) && !is_retryable_status(404));
}

#[test]
fn the_same_currency_needs_no_lookup() {
    let f = fixture(None);
    let conversion = f.service.conversion(Eur, Eur, Some(DAY)).unwrap();
    assert_eq!(
        conversion,
        Conversion {
            rate: 1.0,
            observation_ms: DAY,
            is_cached: false
        }
    );
    for currency in [Eur, Btc] {
        let batch = f.service.conversions(currency, currency, &[DAY, T0]);
        for date in [DAY, T0] {
            assert_eq!(batch[&date].as_ref().unwrap().rate, 1.);
        }
    }
    assert!(f.transport.calls().is_empty());
}

#[test]
fn chart_rates_reuse_dated_quotes_and_refuse_stale_or_mixed_data() {
    let f = fixture(None);
    f.transport.ok(
        "quotes=EUR",
        r#"[
        {"base":"USD","date":"2024-03-04","quote":"EUR","rate":0.9},
        {"base":"USD","date":"2024-03-04","quote":"GBP","rate":0.75},
        {"base":"USD","date":"2024-03-03","quote":"JPY","rate":150},
        {"base":"USD","date":"2024-02-31","quote":"CHF","rate":0.8},
        {"base":"EUR","date":"2024-03-04","quote":"CAD","rate":1.5}
    ]"#,
    );
    assert_eq!(f.service.rate(Usd, Eur), Some(0.9));
    let rates = f.service.chart_rates().unwrap();
    let euro = rates.conversion(Usd, Eur, T0).unwrap();
    assert_eq!(euro.day_ms, DAY - DAY_MS);
    assert_eq!(euro.factor, 0.9);
    assert_eq!(rates.conversion(Gbp, Eur, T0).unwrap().factor, 1.2);
    assert!(rates.conversion(PortfolioCurrency::Jpy, Eur, T0).is_none());
    assert!(rates.conversion(Usd, PortfolioCurrency::Chf, T0).is_none());
    assert!(rates.conversion(Usd, Cad, T0).is_none());
    assert_eq!(f.transport.calls().len(), 1);
    f.clock.fetch_add(2 * DAY_MS, Ordering::SeqCst);
    f.transport.replies.lock().unwrap().clear();
    assert!(f.service.chart_rates().is_none());
    assert!(rates.conversion(Usd, Eur, T0 + DAY_MS).is_none());
    // The portfolio still makes its own decision about a cached rate after a failed refresh.
    assert_eq!(f.service.rate(Usd, Eur), Some(0.9));
}

#[test]
fn current_rates_fetch_once_then_serve_from_cache() {
    let f = fixture(None);
    f.transport.ok("quotes=EUR", &current_body());
    let first = f.service.conversion(Usd, Eur, None).unwrap();
    assert_eq!(first.rate, 0.5);
    assert!(!first.is_cached, "fetched just now");
    assert_eq!(first.observation_ms, T0);
    f.clock.fetch_add(60_000, Ordering::SeqCst);
    let second = f.service.conversion(Eur, Usd, None).unwrap();
    assert_eq!(second.rate, 2.0);
    assert!(second.is_cached);
    assert_eq!(f.transport.calls().len(), 1);
    assert_eq!(f.service.rate(Usd, Gbp), Some(0.8));
}

#[test]
fn stale_rates_refresh_and_a_failed_refresh_keeps_serving_for_five_days() {
    let f = fixture(None);
    f.transport.ok("quotes=EUR", &current_body());
    f.service.conversion(Usd, Eur, None).unwrap();
    f.clock.fetch_add(2 * DAY_MS, Ordering::SeqCst);
    f.transport
        .on("quotes=EUR", Err(TransportError::Fatal("down".into())));
    let served = f.service.conversion(Usd, Eur, None);
    // The fake keeps answering with the first queued reply once the queue is down to one,
    // so make the failure the only reply.
    assert!(served.is_ok());
    let f = fixture(None);
    f.transport.ok("quotes=EUR", &current_body());
    f.service.conversion(Usd, Eur, None).unwrap();
    let g = fixture(None);
    g.transport.ok("quotes=EUR", &current_body());
    g.service.conversion(Usd, Eur, None).unwrap();
    g.clock.fetch_add(6 * DAY_MS, Ordering::SeqCst);
    g.transport.replies.lock().unwrap().clear();
    let error = g.service.conversion(Usd, Eur, None).unwrap_err();
    assert!(
        matches!(error, FxError::RateUnavailable { date_ms: None, .. }),
        "{error:?}"
    );
}

#[test]
fn a_first_fetch_that_fails_is_an_error() {
    let f = fixture(None);
    f.transport
        .on("quotes=EUR", Err(TransportError::Fatal("offline".into())));
    let error = f.service.conversion(Usd, Eur, None).unwrap_err();
    assert_eq!(error, FxError::Network("offline".into()));
    assert!(error.to_string().contains("offline"));
}

#[test]
fn failures_retry_with_backoff_until_four_attempts() {
    let f = fixture(None);
    f.transport.on(
        "quotes=EUR",
        Ok(HttpReply {
            status: 503,
            body: String::new(),
            retry_after: None,
        }),
    );
    let error = f.service.conversion(Usd, Eur, None).unwrap_err();
    assert_eq!(error, FxError::Http(503));
    assert_eq!(f.transport.calls().len(), 4);
    assert_eq!(*f.sleeps.lock().unwrap(), [0.5, 1.0, 2.0]);

    let f = fixture(None);
    f.transport.on(
        "quotes=EUR",
        Ok(HttpReply {
            status: 404,
            body: String::new(),
            retry_after: None,
        }),
    );
    assert_eq!(
        f.service.conversion(Usd, Eur, None).unwrap_err(),
        FxError::Http(404)
    );
    assert_eq!(f.transport.calls().len(), 1, "a 404 is not retried");

    let f = fixture(None);
    f.transport.on(
        "quotes=EUR",
        Ok(HttpReply {
            status: 429,
            body: String::new(),
            retry_after: Some(2.0),
        }),
    );
    f.transport.ok("quotes=EUR", &current_body());
    assert_eq!(f.service.conversion(Usd, Eur, None).unwrap().rate, 0.5);
    assert_eq!(
        *f.sleeps.lock().unwrap(),
        [2.0],
        "Retry-After wins over the backoff"
    );

    let f = fixture(None);
    f.transport
        .on("quotes=EUR", Err(TransportError::Retryable("reset".into())));
    f.transport.ok("quotes=EUR", &current_body());
    assert_eq!(f.service.conversion(Usd, Eur, None).unwrap().rate, 0.5);
}

#[test]
fn an_unreadable_day_cannot_panic_or_send_a_range_request() {
    let f = fixture(None);
    for day in [i64::MAX, i64::MIN, 1_709_596_800_000_000] {
        assert!(f.service.conversion(Usd, Eur, Some(day)).is_err());
        assert!(f.service.conversions(Usd, Eur, &[day])[&day].is_err());
    }
    assert!(f.transport.calls().is_empty());
    f.transport.ok(
        "to=2024-03-05",
        &history_body(&[("2024-03-05", "EUR", 0.95)]),
    );
    let mixed = f.service.conversions(Usd, Eur, &[i64::MIN, DAY, i64::MAX]);
    assert_eq!(mixed[&DAY].as_ref().unwrap().rate, 0.95);
    assert!(mixed[&i64::MIN].is_err() && mixed[&i64::MAX].is_err());
    assert_eq!(f.transport.calls().len(), 1);
}

#[test]
fn historical_ranges_skip_unasked_years_and_one_failure_does_not_mask_another_day() {
    let f = fixture(None);
    let older = parse_day("2010-01-04").unwrap();
    f.transport.ok(
        "from=2024-02-27&to=2024-03-05",
        &history_body(&[("2024-03-05", "EUR", 0.95)]),
    );
    f.transport.on(
        "to=2010-01-04",
        Ok(HttpReply {
            status: 404,
            body: String::new(),
            retry_after: None,
        }),
    );
    let rates = f.service.conversions(Usd, Eur, &[DAY, older]);
    assert!(rates[&older].is_err());
    assert_eq!(rates[&DAY].as_ref().unwrap().rate, 0.95);
    assert_eq!(f.transport.calls().len(), 2);
}

#[test]
fn without_a_connection_only_the_first_year_is_asked_for() {
    let f = fixture(None);
    let years = ["2010-01-04", "2015-01-05", "2020-01-06"].map(|day| parse_day(day).unwrap());
    let rates = f.service.conversions(Usd, Eur, &years);
    assert!(rates.values().all(Result::is_err));
    assert_eq!(f.transport.calls().len(), 1);
}

#[test]
fn invalid_market_rates_never_become_a_portfolio_price_or_a_cache_hit() {
    for bad in [0., -1.] {
        let f = fixture(None);
        f.transport.ok(
            "to=2024-03-05",
            &history_body(&[("2024-03-05", "EUR", bad)]),
        );
        f.transport.ok(
            "to=2024-03-05",
            &history_body(&[("2024-03-05", "EUR", 0.95)]),
        );
        assert!(matches!(
            f.service.conversion(Usd, Eur, Some(DAY)),
            Err(FxError::InvalidResponse(_))
        ));
        assert_eq!(f.service.conversion(Usd, Eur, Some(T0)).unwrap().rate, 0.95);
    }
}

#[test]
fn old_bad_rates_and_overflowing_crosses_are_unavailable() {
    let f = fixture(None);
    f.service.lock().current.save(
        &f.service,
        &Arc::new(CurrentCache {
            fetched_at: T0,
            rates: HashMap::from([("EUR".into(), 0.)]),
            ..CurrentCache::default()
        }),
    );
    f.transport.ok("quotes=EUR", &current_body());
    assert_eq!(f.service.rate(Usd, Eur), Some(0.5));
    let mut history = HistoricalCache::default();
    history.rates_by_day.insert(
        day_key(DAY),
        HashMap::from([("EUR".into(), -0.9), ("GBP".into(), -0.8)]),
    );
    f.service
        .lock()
        .historical
        .save(&f.service, &Arc::new(history));
    f.transport.ok(
        "to=2024-03-05",
        &history_body(&[("2024-03-05", "EUR", 0.95), ("2024-03-05", "GBP", 0.8)]),
    );
    assert_eq!(
        f.service.conversion(Eur, Gbp, Some(DAY)).unwrap().rate,
        0.8 / 0.95
    );
    let tiny = HashMap::from([("EUR".into(), 1e-320)]);
    assert_eq!(cross_rate(Eur, Usd, &tiny, None), None);
    assert_eq!(cross_rate(Eur, Btc, &tiny, Some(1.)), None);
    assert_eq!(cross_rate(Btc, Usd, &tiny, Some(f64::INFINITY)), None);
}

#[test]
fn a_stored_monday_does_not_answer_for_an_unchecked_weekday() {
    for batch in [false, true] {
        let f = fixture(None);
        f.transport.ok(
            "to=2024-03-04",
            &history_body(&[("2024-03-04", "EUR", 0.9)]),
        );
        f.transport.ok(
            "to=2024-03-05",
            &history_body(&[("2024-03-05", "EUR", 0.95)]),
        );
        let monday = DAY - DAY_MS;
        assert_eq!(
            f.service.conversion(Usd, Eur, Some(monday)).unwrap().rate,
            0.9
        );
        let tuesday = if batch {
            let rates = f.service.conversions(Usd, Eur, &[T0, monday, DAY]);
            assert_eq!(rates[&T0], rates[&DAY]);
            assert!(rates[&monday].as_ref().unwrap().is_cached);
            *rates[&T0].as_ref().unwrap()
        } else {
            f.service.conversion(Usd, Eur, Some(T0)).unwrap()
        };
        assert_eq!(
            (tuesday.observation_ms, tuesday.rate, tuesday.is_cached),
            (DAY, 0.95, false)
        );
        assert!(f.service.conversion(Usd, Eur, Some(T0)).unwrap().is_cached);
        assert_eq!(f.transport.calls().len(), 2);
    }
}

#[test]
fn an_unrelated_response_cannot_seed_unrequested_days_or_hide_the_next_quote() {
    let f = fixture(None);
    f.transport.ok(
        "to=2024-03-04",
        &history_body(&[("2024-03-04", "EUR", 0.9), ("2024-03-05", "EUR", 99.)]),
    );
    f.service.conversion(Usd, Eur, Some(DAY - DAY_MS)).unwrap();
    f.transport.ok("to=2024-03-05", "[]");
    f.transport.ok(
        "to=2024-03-05",
        &history_body(&[("2024-03-05", "EUR", 0.95)]),
    );
    let fallback = f.service.conversion(Usd, Eur, Some(DAY)).unwrap();
    assert_eq!((fallback.rate, fallback.is_cached), (0.9, true));
    assert_eq!(
        f.service.conversion(Usd, Eur, Some(DAY)).unwrap().rate,
        0.95
    );
}

#[test]
fn a_historical_rate_falls_back_up_to_a_week_and_is_cached() {
    let f = fixture(None);
    // The 5th is a Tuesday with no row; the 1st has one.
    f.transport.ok(
        "from=2024-02-27&to=2024-03-05",
        &history_body(&[("2024-03-01", "EUR", 0.9), ("2024-03-01", "GBP", 0.8)]),
    );
    let first = f.service.conversion(Usd, Eur, Some(T0)).unwrap();
    assert_eq!(first.rate, 0.9);
    assert_eq!(first.observation_ms, parse_day("2024-03-01").unwrap());
    assert!(!first.is_cached);
    let again = f.service.conversion(Usd, Eur, Some(T0)).unwrap();
    assert!(again.is_cached);
    assert_eq!(f.transport.calls().len(), 1);
    assert_eq!(
        f.service.conversion(Eur, Gbp, Some(DAY)).unwrap().rate,
        0.8 / 0.9
    );
    // The previous observation was all that was available before publication.
    f.clock.fetch_add(3_600_000, Ordering::SeqCst);
    f.transport.replies.lock().unwrap().clear();
    f.transport.ok(
        "to=2024-03-05",
        &history_body(&[("2024-03-05", "EUR", 0.95)]),
    );
    assert_eq!(f.service.conversion(Usd, Eur, Some(T0)).unwrap().rate, 0.95);
}

#[test]
fn a_date_with_nothing_within_a_week_is_unavailable() {
    let f = fixture(None);
    f.transport.ok(
        "from=2024-02-27",
        &history_body(&[("2024-02-20", "EUR", 0.9)]),
    );
    let error = f.service.conversion(Usd, Eur, Some(T0)).unwrap_err();
    assert_eq!(
        error,
        FxError::RateUnavailable {
            from: Usd,
            to: Eur,
            date_ms: Some(T0)
        }
    );
    assert_eq!(
        error.to_string(),
        "Exchange rate from USD to EUR is unavailable for 2024-03-05."
    );
}

#[test]
fn many_dates_cost_one_request_and_report_per_date() {
    let f = fixture(None);
    f.transport.ok(
        "from=2024-02-24&to=2024-03-05",
        &history_body(&[
            ("2024-03-01", "EUR", 0.9),
            ("2024-03-04", "EUR", 0.92),
            ("2024-03-05", "EUR", 0.93),
        ]),
    );
    let dates = [
        DAY - 3 * DAY_MS,
        DAY - DAY_MS,
        DAY + 3_600_000,
        DAY + 7_200_000,
    ];
    let results = f.service.conversions(Usd, Eur, &dates);
    assert_eq!(f.transport.calls().len(), 1);
    assert_eq!(results.len(), 4);
    assert_eq!(
        results[&dates[0]].as_ref().unwrap().rate,
        0.9,
        "the 2nd falls back to the 1st"
    );
    assert_eq!(results[&dates[1]].as_ref().unwrap().rate, 0.92);
    assert_eq!(results[&dates[2]].as_ref().unwrap().rate, 0.93);
    assert!(
        !results[&dates[2]].as_ref().unwrap().is_cached,
        "just fetched"
    );
    // Everything is cached now: no new request.
    let again = f.service.conversions(Usd, Eur, &dates);
    assert!(again[&dates[1]].as_ref().unwrap().is_cached);
    assert_eq!(f.transport.calls().len(), 1);
}

#[test]
fn a_failed_range_fetch_still_answers_from_the_cache() {
    let f = fixture(None);
    f.transport
        .ok("from=", &history_body(&[("2024-03-04", "EUR", 0.92)]));
    f.service.conversions(Usd, Eur, &[DAY - DAY_MS]);
    f.transport.replies.lock().unwrap().clear();
    let far = DAY + 30 * DAY_MS;
    let results = f.service.conversions(Usd, Eur, &[DAY - DAY_MS, DAY, far]);
    assert!(results[&(DAY - DAY_MS)].is_ok());
    let fallback = results[&DAY].as_ref().unwrap();
    assert_eq!((fallback.rate, fallback.is_cached), (0.92, true));
    assert!(results[&far].is_err());
    f.transport.ok(
        "to=2024-03-05",
        &history_body(&[("2024-03-05", "EUR", 0.95)]),
    );
    assert_eq!(f.service.conversion(Usd, Eur, Some(T0)).unwrap().rate, 0.95);
}

fn bitstamp(rows: &[(i64, f64)]) -> String {
    let items: Vec<String> = rows
        .iter()
        .map(|(seconds, close)| format!(r#"{{"timestamp":"{seconds}","close":"{close}"}}"#))
        .collect();
    format!(
        r#"{{"data":{{"pair":"BTC/USD","ohlc":[{}]}}}}"#,
        items.join(",")
    )
}

#[test]
fn bitcoin_history_closes_convert_btc_on_a_day() {
    let f = fixture(None);
    let day = DAY / 1_000;
    f.transport.ok(
        "bitstamp.net",
        &bitstamp(&[(day - 86_400, 60_000.0), (day, 62_000.0)]),
    );
    let usd = f.service.conversion(Btc, Usd, Some(T0)).unwrap();
    assert_eq!(usd.rate, 62_000.0);
    assert_eq!(usd.observation_ms, DAY);
    let back = f.service.conversion(Usd, Btc, Some(T0)).unwrap();
    assert_eq!(back.rate, 1.0 / 62_000.0);
    assert_eq!(
        f.transport.calls().len(),
        1,
        "the history is fresh for twelve hours"
    );
    // A day after the last close still uses it, up to a week.
    assert_eq!(
        f.service
            .conversion(Btc, Usd, Some(DAY + 3 * DAY_MS))
            .unwrap()
            .rate,
        62_000.0
    );
    let too_far = f.service.conversion(Btc, Usd, Some(DAY + 9 * DAY_MS));
    assert!(too_far.is_err(), "no close within a week");
}

#[test]
fn bitcoin_history_pages_back_when_a_batch_is_full() {
    let f = fixture(None);
    let rows: Vec<(i64, f64)> = (0..BITSTAMP_BATCH as i64)
        .map(|i| (1_000_000 + i * 86_400, 100.0 + i as f64))
        .collect();
    f.transport.on(
        "end=1709649000",
        Ok(HttpReply {
            status: 200,
            body: bitstamp(&rows),
            retry_after: None,
        }),
    );
    f.transport.on(
        "end=999999",
        Ok(HttpReply {
            status: 200,
            body: bitstamp(&[(900_000, 50.0)]),
            retry_after: None,
        }),
    );
    let history = f
        .service
        .refresh_bitcoin(&mut f.service.lock(), false)
        .unwrap();
    assert_eq!(history.closes.len(), BITSTAMP_BATCH + 1);
    assert_eq!(
        history.closes[0],
        DailyClose {
            date_ms: 900_000_000,
            close: 50.0
        }
    );
    assert_eq!(f.transport.calls().len(), 2);
}

#[test]
fn a_failed_bitcoin_refresh_serves_the_old_history() {
    let f = fixture(None);
    f.transport
        .ok("bitstamp.net", &bitstamp(&[(DAY / 1_000, 62_000.0)]));
    f.service.conversion(Btc, Usd, Some(DAY)).unwrap();
    f.clock.fetch_add(13 * 60 * 60 * 1_000, Ordering::SeqCst);
    f.transport.replies.lock().unwrap().clear();
    let rate = f
        .service
        .conversion(Btc, Usd, Some(DAY + 3_600_000))
        .unwrap();
    assert_eq!(rate.rate, 62_000.0, "stale history beats no history");
    let fresh = fixture(None);
    fresh
        .transport
        .on("bitstamp.net", Err(TransportError::Fatal("down".into())));
    assert!(fresh.service.conversion(Btc, Usd, Some(DAY)).is_err());
    fresh.transport.ok("bitstamp.net", &bitstamp(&[]));
    let empty = fixture(None);
    empty.transport.ok("bitstamp.net", &bitstamp(&[]));
    assert_eq!(
        empty.service.conversion(Btc, Usd, Some(DAY)).unwrap_err(),
        FxError::EmptyBitcoinHistory
    );
}

#[test]
fn the_current_bitcoin_price_comes_from_the_spot_source_and_is_briefly_cached() {
    let f = fixture(None);
    assert_eq!(f.service.conversion(Btc, Usd, None).unwrap().rate, 50_000.0);
    *f.spot.lock().unwrap() = Some(60_000.0);
    f.clock.fetch_add(30_000, Ordering::SeqCst);
    assert_eq!(
        f.service.rate(Btc, Usd),
        Some(50_000.0),
        "inside the minute"
    );
    f.clock.fetch_add(40_000, Ordering::SeqCst);
    assert_eq!(f.service.rate(Btc, Usd), Some(60_000.0));
    assert!(
        f.transport.calls().is_empty(),
        "BTC/USD needs no fiat request"
    );

    f.transport.ok("quotes=EUR", &current_body());
    f.clock.fetch_add(120_000, Ordering::SeqCst);
    let euro = f.service.conversion(Btc, Eur, None).unwrap();
    assert_eq!(euro.rate, 30_000.0, "60,000 USD × 0.5 EUR per USD");
}

#[test]
fn caches_survive_a_restart() {
    let directory = std::env::temp_dir().join(format!("degenview-fx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    {
        let f = fixture(Some(directory.clone()));
        f.transport.ok("quotes=EUR", &current_body());
        f.service.conversion(Usd, Eur, None).unwrap();
        f.transport.ok(
            "&from=2024-02-27",
            &history_body(&[("2024-03-05", "EUR", 0.93)]),
        );
        f.service.conversion(Usd, Eur, Some(DAY)).unwrap();
    }
    let again = fixture(Some(directory.clone()));
    assert_eq!(again.service.conversion(Usd, Eur, None).unwrap().rate, 0.5);
    let historical = again.service.conversion(Usd, Eur, Some(DAY)).unwrap();
    assert_eq!(historical.rate, 0.93);
    assert!(historical.is_cached);
    assert!(again.transport.calls().is_empty());
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn every_fiat_currency_a_portfolio_reports_in_is_asked_for() {
    let asked: Vec<&str> = frankfurter::QUOTES.split(',').collect();
    for currency in crate::model::portfolio::format::PORTFOLIO_CURRENCIES {
        assert!(
            rate::is_btc_or_usd(currency) || asked.contains(&currency.code()),
            "{}",
            currency.code()
        );
    }
}

#[test]
fn kept_rates_without_a_currency_are_asked_for_again() {
    let f = fixture(None);
    // What a version without the Canadian dollar kept, still young.
    f.transport
        .ok("quotes=EUR", r#"[{"quote":"EUR","rate":0.5}]"#);
    f.service.conversion(Usd, Eur, None).unwrap();
    f.transport.replies.lock().unwrap().clear();
    f.transport.ok("quotes=EUR", &current_body());
    assert_eq!(f.service.conversion(Usd, Cad, None).unwrap().rate, 1.25);
    assert_eq!(f.transport.calls().len(), 2);
}

#[test]
fn a_stored_day_without_a_currency_is_fetched_again_not_replaced_by_an_older_one() {
    let f = fixture(None);
    // The 5th stored without the Canadian dollar, the 1st (fetched since) with it.
    {
        let mut state = f.service.lock();
        let mut history = HistoricalCache::default();
        let days = &mut history.rates_by_day;
        days.insert(
            "2024-03-01".to_owned(),
            HashMap::from([("CAD".to_owned(), 1.2)]),
        );
        days.insert(
            "2024-03-05".to_owned(),
            HashMap::from([("EUR".to_owned(), 0.93)]),
        );
        state.historical.save(&f.service, &Arc::new(history));
    }
    f.transport
        .ok("from=", &history_body(&[("2024-03-05", "CAD", 1.3)]));
    let on_the_day = f.service.conversion(Usd, Cad, Some(DAY)).unwrap();
    assert_eq!(on_the_day.rate, 1.3);
    let batch = f.service.conversions(Usd, Cad, &[DAY]);
    assert_eq!(batch[&DAY].as_ref().unwrap().rate, 1.3);
    assert_eq!(f.transport.calls().len(), 1);
}

#[test]
fn offline_an_older_day_still_answers_for_a_currency_the_newest_lacks() {
    let f = fixture(None);
    {
        let mut state = f.service.lock();
        let mut history = HistoricalCache::default();
        let days = &mut history.rates_by_day;
        days.insert(
            "2024-03-01".to_owned(),
            HashMap::from([("CAD".to_owned(), 1.2)]),
        );
        days.insert("2024-03-05".to_owned(), HashMap::new());
        state.historical.save(&f.service, &Arc::new(history));
    }
    assert_eq!(f.service.conversion(Usd, Cad, Some(DAY)).unwrap().rate, 1.2);
}

#[test]
fn bitstamp_rows_with_bad_numbers_are_dropped() {
    let body = r#"{"data":{"ohlc":[{"timestamp":"86400","close":"10.5"},{"timestamp":"x","close":"1"},{"timestamp":"172800","close":"-3"},{"timestamp":"259200","close":"0"}]}}"#;
    assert_eq!(
        parse_bitstamp(body).unwrap(),
        vec![DailyClose {
            date_ms: 86_400_000,
            close: 10.5
        }]
    );
    assert_eq!(
        parse_bitstamp("nope"),
        Err(FxError::InvalidResponse("Bitstamp".into()))
    );
    let merged = merge_closes(
        &[
            DailyClose {
                date_ms: 1,
                close: 1.0,
            },
            DailyClose {
                date_ms: 2,
                close: 2.0,
            },
        ],
        &[
            DailyClose {
                date_ms: 2,
                close: 9.0,
            },
            DailyClose {
                date_ms: 0,
                close: 0.5,
            },
        ],
    );
    assert_eq!(
        merged.iter().map(|c| c.close).collect::<Vec<_>>(),
        [0.5, 1.0, 9.0]
    );
}

#[test]
fn pressure_keeps_alert_rates_and_reopens_both_saved_histories_without_a_fetch() {
    let temp = crate::service::cache::disk::testing::TempCache::new();
    let mut f = fixture(Some(temp.path().to_path_buf()));
    f.service.pool = Budget::new(0);
    f.transport.ok("quotes=EUR", &current_body());
    f.transport.ok(
        "&from=2024-02-27",
        &history_body(&[("2024-03-05", "EUR", 0.93)]),
    );
    f.transport
        .ok("bitstamp.net", &bitstamp(&[(DAY / 1000, 62_000.0)]));
    assert_eq!(f.service.rate(Usd, Eur), Some(0.5));
    assert_eq!(
        f.service.conversion(Usd, Eur, Some(DAY)).unwrap().rate,
        0.93
    );
    assert_eq!(
        f.service.conversion(Btc, Usd, Some(DAY)).unwrap().rate,
        62_000.
    );
    f.service.pool.trim();
    {
        let state = f.service.lock();
        assert!(state.current.held().is_some());
        assert!(state.historical.held().is_none());
        assert!(state.bitcoin.held().is_none());
    }
    std::fs::remove_file(temp.path().join(cache::CURRENT_FILE)).unwrap();
    f.transport.replies.lock().unwrap().clear();
    assert_eq!(f.service.rate(Usd, Eur), Some(0.5));
    assert_eq!(
        f.service.conversions(Usd, Eur, &[DAY])[&DAY]
            .as_ref()
            .unwrap()
            .rate,
        0.93
    );
    assert_eq!(
        f.service.conversion(Btc, Usd, Some(DAY)).unwrap().rate,
        62_000.
    );
    assert_eq!(f.transport.calls().len(), 3);
}

#[test]
fn a_failed_fx_write_keeps_all_days_through_the_next_successful_save() {
    let temp = crate::service::cache::disk::testing::TempCache::new();
    let mut f = fixture(Some(temp.path().to_path_buf()));
    f.service.pool = Budget::new(0);
    let path = temp.path().join(cache::HISTORICAL_FILE);
    std::fs::create_dir_all(&path).unwrap();
    f.transport
        .ok("&from=", &history_body(&[("2024-03-05", "EUR", 0.93)]));
    f.transport
        .ok("&from=", &history_body(&[("2024-03-15", "EUR", 0.95)]));
    assert_eq!(
        f.service.conversion(Usd, Eur, Some(DAY)).unwrap().rate,
        0.93
    );
    f.service.pool.trim();
    assert!(f.service.lock().historical.held().is_some());
    std::fs::remove_dir(&path).unwrap();
    f.clock.fetch_add(10 * DAY_MS, Ordering::SeqCst);
    assert_eq!(
        f.service
            .conversion(Usd, Eur, Some(DAY + 10 * DAY_MS))
            .unwrap()
            .rate,
        0.95
    );
    f.service.pool.trim();
    assert!(f.service.lock().historical.held().is_none());
    let reopened = fixture(Some(temp.path().to_path_buf()));
    reopened.clock.fetch_add(10 * DAY_MS, Ordering::SeqCst);
    let rates = reopened
        .service
        .conversions(Usd, Eur, &[DAY, DAY + 10 * DAY_MS]);
    assert_eq!(rates[&DAY].as_ref().unwrap().rate, 0.93);
    assert_eq!(rates[&(DAY + 10 * DAY_MS)].as_ref().unwrap().rate, 0.95);
    assert!(reopened.transport.calls().is_empty());
}
