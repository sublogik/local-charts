//! Twelve Data candles: `/time_series?symbol=&interval=&outputsize=&end_date=&timezone=UTC&order=asc`,
//! up to 5,000 rows a request, the newest ones up to `end_date`, whose bars carry the volume
//! where the market has one (a currency pair has none).
//!
//! Read 2026-12-22: `datetime` is `YYYY-MM-DD HH:MM:SS` in UTC for a bar of a day or less (the
//! `timezone` parameter), and a plain date for a day, a week (its Monday) and a month (its 1st),
//! which has no clock and is the day of the exchange. `end_date` counts a bar of a day or more as
//! closing at the end of its day: `2026-12-18` leaves out that day's bar, `2026-12-18 23:59:59`
//! has it. A request is one credit, however many rows it holds.

use super::TwelveData;
use super::wire::{Api, MARKET_STATUSES, symbol};
use crate::error::ProviderError;
use crate::kline_endpoint::{self, KlineEndpoint};
use crate::paging::{HistoryStart, Paging};
use crate::ports::http::Retry;
use crate::venue::candles::{CandleRequest, CandleSource};
use crate::venue::ticker::{json, number};
use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
use local_charts_market_core::market::bucket::{FoldPlan, Grid};
use local_charts_market_core::{DataSource, Kline, TimeUnit, Timeframe, VenueSymbol};
use serde_json::Value;
use std::time::Duration;

/// The most rows one request returns.
const MAX_PER_REQUEST: usize = 5_000;

/// Twenty requests deep: a credit each, on a plan that has 800 a day.
const PAGING: Paging = Paging {
    page: MAX_PER_REQUEST,
    max_candles: 20 * MAX_PER_REQUEST,
    pause: Duration::ZERO,
    history_start: HistoryStart::ShortPage,
};

/// The `interval` Twelve Data takes for a native length.
fn interval(bar: Timeframe) -> Option<&'static str> {
    Some(match (bar.count(), bar.unit()) {
        (1, TimeUnit::Minute) => "1min",
        (5, TimeUnit::Minute) => "5min",
        (15, TimeUnit::Minute) => "15min",
        (30, TimeUnit::Minute) => "30min",
        (1, TimeUnit::Hour) => "1h",
        (4, TimeUnit::Hour) => "4h",
        (1, TimeUnit::Day) => "1day",
        (1, TimeUnit::Week) => "1week",
        (1, TimeUnit::Month) => "1month",
        _ => return None,
    })
}

/// Whether a bar of `base` is dated by a day and not a clock.
fn is_dated(base: Timeframe) -> bool {
    matches!(
        base.unit(),
        TimeUnit::Day | TimeUnit::Week | TimeUnit::Month
    )
}

/// `end_date` for the candles that open before `before_ms`: the last second a bar of `base` that
/// opens in time can be had by.
fn end_date(base: Timeframe, before_ms: i64) -> String {
    let last = (before_ms - 1).div_euclid(1000);
    let (year, month, day) = civil_from_days(last.div_euclid(86_400));
    let second = last.rem_euclid(86_400);
    let clock = if is_dated(base) {
        (23, 59, 59)
    } else {
        (second / 3_600, second % 3_600 / 60, second % 60)
    };
    format!(
        "{year:04}-{month:02}-{day:02}%20{:02}:{:02}:{:02}",
        clock.0, clock.1, clock.2
    )
}

impl Api {
    /// The candles `request` names, signed with `key`, as of `now_ms`.
    pub(super) fn candles(
        &self,
        key: &str,
        now_ms: i64,
        request: &CandleRequest<'_>,
    ) -> Result<Vec<Kline>, ProviderError> {
        let endpoint = Klines {
            api: self,
            key,
            grid: request.symbol.grid(),
        };
        kline_endpoint::candles(&endpoint, now_ms, request)
    }
}

struct Klines<'a> {
    api: &'a Api,
    key: &'a str,
    grid: Grid,
}

impl KlineEndpoint for Klines<'_> {
    const SOURCE: DataSource = DataSource::TwelveData;
    const PAGING: Paging = PAGING;
    // The hours around the session come only with `prepost=true`, which is never asked for.
    const SESSION_ONLY: bool = true;

    fn fold_plan(
        &self,
        symbol: &VenueSymbol,
        timeframe: Timeframe,
    ) -> Result<FoldPlan, ProviderError> {
        crate::candles::market_plan(symbol, timeframe)
    }

    fn page(
        &self,
        id: &str,
        base: Timeframe,
        limit: usize,
        before: Option<i64>,
    ) -> Result<Vec<Kline>, ProviderError> {
        let length = interval(base)
            .ok_or_else(|| ProviderError::unsupported(DataSource::TwelveData, base))?;
        let mut path = format!(
            "/time_series?symbol={}&interval={length}&outputsize={}&timezone=UTC&order=asc",
            symbol(id)?,
            limit.clamp(1, MAX_PER_REQUEST),
        );
        if let Some(before) = before {
            path.push_str(&format!("&end_date={}", end_date(base, before)));
        }
        let body = self
            .api
            .get(self.key, &path, MARKET_STATUSES, Retry::Transient)?;
        let mut candles = parse(&body, base, self.grid)?;
        candles.retain(|candle| before.is_none_or(|before| candle.open_time < before));
        Ok(candles)
    }
}

impl CandleSource for TwelveData {
    fn request_reach(&self) -> Option<usize> {
        Some(PAGING.max_candles)
    }

    fn fetch_candles(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
        self.api.candles(&self.key()?, self.clock.now_ms(), request)
    }
}

/// When a bar written `text` opens, in milliseconds: its clock in UTC, or the midnight of its day.
fn opens(text: &str) -> Option<i64> {
    let (date, clock) = match text.trim().split_once(' ') {
        Some((date, clock)) => (date, Some(clock)),
        None => (text.trim(), None),
    };
    let mut parts = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    // Civil arithmetic rolls an impossible date into the next month.
    if civil_from_days(days) != (year, month, day) {
        return None;
    }
    let mut seconds = days * 86_400;
    if let Some(clock) = clock {
        let mut parts = clock.splitn(3, ':').map(|part| part.parse::<i64>().ok());
        let (hour, minute, second) = (parts.next()??, parts.next()??, parts.next()??);
        if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..60).contains(&second) {
            return None;
        }
        seconds += hour * 3_600 + minute * 60 + second;
    }
    Some(seconds * 1000)
}

/// `{"values":[{"datetime","open","high","low","close","volume"}],"status":"ok"}`, the numbers
/// written as text and the newest row last (`order=asc`). A currency pair has no `volume`.
fn parse(body: &str, bar: Timeframe, grid: Grid) -> Result<Vec<Kline>, ProviderError> {
    let malformed = |what: &str| ProviderError::malformed(DataSource::TwelveData, what);
    let value = json(DataSource::TwelveData, body)?;
    let rows = value
        .get("values")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("expected a candle list"))?;
    let candles = rows
        .iter()
        .map(|row| {
            let field = |key: &str| {
                number(row.get(key))
                    .filter(|price| price.is_finite())
                    .ok_or_else(|| malformed("expected candle numbers"))
            };
            let open_time = row
                .get("datetime")
                .and_then(Value::as_str)
                .and_then(opens)
                .ok_or_else(|| malformed("invalid candle time"))?;
            Ok(Kline {
                open_time,
                close_time: grid.next_bucket_start_ms(bar, open_time) - 1,
                open: field("open")?,
                high: field("high")?,
                low: field("low")?,
                close: field("close")?,
                volume: number(row.get("volume")).unwrap_or(0.0),
            })
        })
        .collect::<Result<Vec<_>, ProviderError>>()?;
    Ok(crate::candles::normalize(candles))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use crate::ports::fakes::Rig;

    const HOURS: &str = r#"{"meta":{"symbol":"AAPL"},"status":"ok","values":[
        {"datetime":"2026-12-21 19:30:00","open":"340.86","high":"341.79","low":"340.75","close":"341.61","volume":"2629860"},
        {"datetime":"2026-12-21 20:30:00","open":"341.60","high":"342.59","low":"341.52","close":"341.91","volume":"4381755"}]}"#;

    fn venue(rig: &Rig) -> TwelveData {
        rig.credentials.save_twelvedata("k");
        TwelveData::new(&rig.context())
    }

    #[test]
    fn a_bar_opens_at_its_clock_in_utc_or_at_the_midnight_of_its_day() {
        assert_eq!(opens("2026-12-21 19:30:00"), Some(1_797_881_400_000));
        assert_eq!(opens("2026-12-21"), Some(1_797_811_200_000));
        assert_eq!(opens("soon"), None);
        assert!(opens("2024-02-29 23:59:59").is_some());
        for invalid in ["2026-02-29", "2026-04-31 10:00:00", "0000-01-01"] {
            assert_eq!(opens(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn a_bad_year_must_not_overflow_the_candle_clock() {
        for year in [i64::MAX, 1_000_000, 10_000] {
            let body = HOURS.replace("2026-12-21", &format!("{year}-12-21"));
            assert!(parse(&body, Timeframe::HOUR_1, Grid::UsEquities).is_err());
        }
    }

    #[test]
    fn a_month_closes_when_the_next_calendar_month_opens() {
        let closes = |month: &str| {
            let body = format!(
                r#"{{"values":[{{"datetime":"{month}","open":"1","high":"1","low":"1","close":"1"}}]}}"#
            );
            parse(&body, Timeframe::MONTH_1, Grid::Utc).unwrap()[0].close_time + 1
        };
        for (month, next) in [
            ("2026-01-01", "2026-02-01"),
            ("2026-02-01", "2026-03-01"),
            ("2028-02-01", "2028-03-01"),
        ] {
            assert_eq!(Some(closes(month)), opens(next), "{month}");
        }
    }

    #[test]
    fn the_last_second_a_bar_can_open_in_is_what_end_date_says() {
        let midnight = 1_797_811_200_000;
        assert_eq!(
            end_date(Timeframe::HOUR_1, midnight),
            "2026-12-20%2023:59:59"
        );
        assert_eq!(
            end_date(Timeframe::DAY_1, midnight),
            "2026-12-20%2023:59:59",
            "the day before is the newest a day's bar may be"
        );
        // A moment in the middle of a day still has that day's own bar in reach.
        assert_eq!(
            end_date(Timeframe::DAY_1, midnight + 43_200_000),
            "2026-12-21%2023:59:59"
        );
        assert_eq!(
            end_date(Timeframe::MINUTE_1, midnight + 43_200_000),
            "2026-12-21%2011:59:59"
        );
    }

    #[test]
    fn an_hour_counts_from_the_open_and_the_last_one_ends_at_the_close() {
        let bars = parse(HOURS, Timeframe::HOUR_1, Grid::UsEquities).unwrap();
        assert_eq!(bars[0].close_time + 1, bars[1].open_time);
        assert_eq!(
            bars[1].close_time + 1,
            opens("2026-12-21 21:00:00").unwrap()
        );
    }

    #[test]
    fn a_share_chart_costs_one_request() {
        let rig = Rig::new();
        rig.http.on("/time_series", r#"{"values":[]}"#);
        let venue = venue(&rig);
        let stock = VenueSymbol::new(DataSource::TwelveData, "AAPL");
        let four = Timeframe::parse("4h").unwrap();
        let _ = venue.fetch_candles(&CandleRequest::latest(&stock, four, 500));
        let mut urls: Vec<_> = rig.http.sent().into_iter().map(|sent| sent.url).collect();
        urls.retain(|url| url.contains("/time_series"));
        assert_eq!(urls.len(), 1, "{urls:?}");
        assert!(urls[0].contains("outputsize=4008"), "{}", urls[0]);
    }

    #[test]
    fn a_share_folds_half_hours_from_the_open_and_stops_at_the_bell() {
        let rig = Rig::new();
        let mut rows: Vec<_> = (0..=14)
            .map(|i| {
                serde_json::json!({
                    "datetime": format!("2026-12-21 {:02}:{:02}:00", 14 + i / 2, 30 * (i % 2)),
                    "open": i, "close": i, "high": i, "low": i, "volume": 1
                })
            })
            .collect();
        // The first regular half hour was corrected. Only the later row counts.
        rows.insert(1, serde_json::json!({
            "datetime":"2026-12-21 14:30:00", "open":98, "high":99, "low":97, "close":98, "volume":10
        }));
        let body = serde_json::json!({"values": rows}).to_string();
        let venue = venue(&rig);
        let stock = VenueSymbol::new(DataSource::TwelveData, "AAPL");
        for hours in [1, 2, 3, 4] {
            rig.http.on("/time_series", &body);
            let timeframe = Timeframe::parse(&format!("{hours}h")).unwrap();
            let candles = venue
                .fetch_candles(&CandleRequest::latest(&stock, timeframe, 20))
                .unwrap();
            let first = &candles[0];
            assert_eq!(first.open_time, opens("2026-12-21 14:30:00").unwrap());
            assert_eq!(first.close_time + 1, first.open_time + hours * 3_600_000);
            assert_eq!(
                (first.open, first.close, first.volume),
                (1., 2. * hours as f64, 2. * hours as f64)
            );
            let last = candles.last().unwrap();
            assert_eq!(
                (last.close, last.close_time + 1),
                (13., opens("2026-12-21 21:00:00").unwrap())
            );
            assert_eq!(candles.iter().map(|c| c.volume).sum::<f64>(), 13.);
        }
        assert!(
            rig.http
                .sent()
                .iter()
                .filter(|r| r.url.contains("/time_series"))
                .all(|r| r.url.contains("interval=30min"))
        );
    }

    #[test]
    fn a_nonfinite_half_hour_must_not_contribute_to_a_share_price() {
        for bad in ["NaN", "inf", "-1e320"] {
            let body = HOURS.replace("341.79", bad);
            assert!(parse(&body, Timeframe::HOUR_1, Grid::UsEquities).is_err());
        }
    }

    #[test]
    fn candles_are_asked_for_in_utc_with_the_key_in_a_header() {
        let rig = Rig::new();
        rig.http.on("/time_series", HOURS);
        let venue = venue(&rig);
        let symbol = VenueSymbol::new(DataSource::TwelveData, "EUR/USD");
        let candles = venue
            .fetch_candles(&CandleRequest::latest(&symbol, Timeframe::HOUR_1, 2))
            .expect("candles");
        assert_eq!(candles.len(), 2);
        assert_eq!(candles[0].open, 340.86);
        assert_eq!(candles[1].volume, 4_381_755.0);
        let sent = rig.http.sent();
        let asked = sent
            .iter()
            .find(|request| request.url.contains("/time_series"))
            .expect("a candle request");
        assert_eq!(
            asked.url,
            "https://api.twelvedata.com/time_series?symbol=EUR%2FUSD&interval=1h&outputsize=2&timezone=UTC&order=asc"
        );
        assert!(!asked.url.contains("apikey"), "the key is in no address");
    }

    #[test]
    fn a_pair_has_no_volume_and_an_unknown_market_says_so() {
        let rig = Rig::new();
        rig.http.on(
            "/time_series",
            r#"{"values":[{"datetime":"2026-12-21","open":"1.07","high":"1.08","low":"1.06","close":"1.07"}],"status":"ok"}"#,
        );
        let venue = venue(&rig);
        let symbol = VenueSymbol::new(DataSource::TwelveData, "EUR/USD");
        let candles = venue
            .fetch_candles(&CandleRequest::latest(&symbol, Timeframe::DAY_1, 1))
            .expect("candles");
        assert_eq!(candles[0].volume, 0.0);

        let bad = VenueSymbol::new(DataSource::TwelveData, "A&B");
        let error = venue
            .fetch_candles(&CandleRequest::latest(&bad, Timeframe::DAY_1, 1))
            .expect_err("no market");
        assert_eq!(error.kind, ErrorKind::UnknownSymbol);
    }
}
