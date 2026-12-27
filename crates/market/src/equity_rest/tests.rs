use super::*;
use crate::ports::fakes::{FixedClock, Rig};
use crate::ports::http::Error;
use crate::venue::candles::{CandleRequest, CandleSource};
use crate::venue::quotes::QuoteRequest;
use degenview_market_core::calendar::days_from_civil;
use degenview_market_core::exchange::Market;
use degenview_market_core::market::session::{self, SessionMode};
use degenview_market_core::{Timeframe, VenueSymbol};
use serde_json::json;

const MINUTE: i64 = 60_000;

fn feeds() -> (Rig, Schwab, Massive, i64) {
    let now = session::open_ms(days_from_civil(2026, 12, 23));
    let rig = Rig::new();
    let mut context = rig.context();
    context.clock = Arc::new(FixedClock::at(now + MINUTE * 10));
    (rig, Schwab::new(&context), Massive::new(&context), now)
}

#[test]
fn each_provider_only_uses_its_own_credentials() {
    let (rig, schwab, massive, _) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Massive, "test-massive");
    let stock = VenueSymbol::new(DataSource::Schwab, "NVDA");
    let error = schwab
        .fetch_candles(&CandleRequest::latest(&stock, Timeframe::DAY_1, 1))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::MissingKey);
    assert_eq!(
        massive.search_tickers("Nvda").unwrap().hits[0].full_symbol,
        "NVDA"
    );
    assert!(schwab.search_tickers("AAPL&x=A").unwrap().hits.is_empty());
    rig.credentials
        .save_equity_token(DataSource::Schwab, "test-schwab");
    for url in [
        "https://api.massive.com/v2/",
        "https://api.schwabapi.com/v1/oauth/",
        "http://api.schwabapi.com/marketdata/v1/quotes",
    ] {
        assert_eq!(schwab.get(url).unwrap_err().kind, ErrorKind::Unauthorized);
    }
    for url in [
        "https://api.schwabapi.com/marketdata/v1/quotes",
        "https://api.massive.com.invalid/v2/",
    ] {
        assert_eq!(massive.get(url).unwrap_err().kind, ErrorKind::Unauthorized);
    }
    // Only the public symbol files may have been requested by the search.
    assert!(rig.http.sent().iter().all(|s| {
        s.headers.is_empty()
            && s.url
                .starts_with("https://www.nasdaqtrader.com/dynamic/SymDir/")
    }));
}

#[test]
fn schwab_uses_bearer_and_millisecond_bounds_and_keeps_only_the_requested_hours() {
    let (rig, schwab, _, open) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Schwab, "test-schwab");
    let candle = |datetime| json!({"datetime":datetime,"open":11.5,"high":12,"low":10,"close":11,"volume":1100});
    let response =
        json!({"candles":[candle(open-MINUTE),candle(open),candle(open+MINUTE)]}).to_string();
    for (hours, n) in [(SessionMode::Extended, 2), (SessionMode::Regular, 1)] {
        rig.http.on("pricehistory", &response);
        let stock = VenueSymbol::new(DataSource::Schwab, "AMD").in_session(hours);
        let data = schwab
            .fetch_candles(&CandleRequest::between(
                &stock,
                Timeframe::MINUTE_1,
                open - (n as i64 - 1) * MINUTE,
                open + MINUTE,
                n,
            ))
            .unwrap();
        assert_eq!(data.len(), n);
        assert_eq!(data.last().unwrap().open_time, open);
        let http = rig.http.sent();
        let request = http.last().unwrap();
        assert!(
            request
                .url
                .contains(&format!("endDate={}", open + MINUTE - 1))
        );
        assert!(
            request
                .url
                .contains(&format!("needExtendedHoursData={}", !hours.is_regular()))
        );
        assert!(request.url.contains("frequencyType=minute&frequency=1"));
        assert!(!request.url.contains("test-schwab"));
        assert_eq!(
            request.headers[0],
            ("Authorization".into(), "Bearer test-schwab".into())
        );
        assert_eq!(request.pace, Some(Pace::Schwab));
    }
}

#[test]
fn massive_descending_pages_have_daily_utc_stamps_and_ascending_order() {
    let (rig, _, massive, _) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Massive, "test-massive");
    let day = days_from_civil(2026, 12, 22);
    let bar = |day| json!({"t":session::midnight_ms(day),"o":12,"h":14,"l":9,"c":10,"v":123.5});
    rig.http.on(
        "/aggs/ticker/BRK.B/range/1/day/",
        &json!({"status":"OK","results":[bar(day+1),bar(day),bar(day)]}).to_string(),
    );
    let stock = VenueSymbol::new(DataSource::Massive, "brk.b").in_session(SessionMode::Hours24);
    let data = massive
        .fetch_candles(&CandleRequest::latest(&stock, Timeframe::DAY_1, 2))
        .unwrap();
    assert_eq!(data.len(), 2);
    assert_eq!(data[0].open_time, day * 86_400_000);
    assert_eq!(data[1].volume, 123.5);
    let sent = rig.http.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].url.contains("adjusted=true&sort=desc&limit=50000"));
    assert_eq!(sent[0].pace, Some(Pace::Massive));
    assert_eq!(sent[0].headers[0].1, "Bearer test-massive");
}

#[test]
fn quotes_use_one_batched_request_and_handle_each_clock() {
    let (rig, schwab, massive, open) = feeds();
    for source in [DataSource::Schwab, DataSource::Massive] {
        rig.credentials.save_equity_token(source, "test");
        let svc: &dyn QuoteSource = if source == DataSource::Schwab {
            &schwab
        } else {
            &massive
        };
        if source == DataSource::Massive {
            rig.http.on("tickers=NVDA,AMD", &json!({"tickers":[{"ticker":"NVDA","lastTrade":{"p":12,"t":open*1_000_000},"prevDay":{"c":10}}]}).to_string());
        } else {
            rig.http.on(
                "symbols=NVDA,AMD",
                &json!({"NVDA":{"quote":{"lastPrice":12,"closePrice":10,"tradeTime":open}}})
                    .to_string(),
            );
        }
        let data = svc
            .fetch_quotes(
                Market::Spot,
                &["NVDA", "AMD"].map(|v| QuoteRequest::plain(source, v)),
            )
            .unwrap();
        let quote = &data.outcome.quotes["NVDA"];
        assert_eq!(quote.previous_day_price, Some(10.0));
        assert_eq!(quote.timestamp_ms, Some(open));
        assert_eq!(quote.price, 12.0);
        assert!(!data.outcome.quotes.contains_key("AMD"));
    }
    assert_eq!(rig.http.sent().len(), 2);
}

#[test]
fn refused_and_malformed_responses_are_distinct_and_never_echo_the_body() {
    for (status, kind) in [
        (401, ErrorKind::Unauthorized),
        (403, ErrorKind::NotInPlan),
        (429, ErrorKind::RateLimited),
        (404, ErrorKind::UnknownSymbol),
    ] {
        let (rig, schwab, massive, _) = feeds();
        for (host, source, feed) in [
            (
                "api.massive.com",
                DataSource::Massive,
                &massive as &dyn CandleSource,
            ),
            (
                "api.schwabapi.com",
                DataSource::Schwab,
                &schwab as &dyn CandleSource,
            ),
        ] {
            rig.credentials.save_equity_token(source, "test");
            rig.http.fail(host, Error::Status(status));
            let stock = VenueSymbol::new(source, "AMD");
            assert_eq!(
                feed.fetch_candles(&CandleRequest::latest(&stock, Timeframe::DAY_1, 2))
                    .unwrap_err()
                    .kind,
                kind,
                "{source:?} {status}"
            );
        }
    }
    let err = wire::decode(
        DataSource::Schwab,
        r#"{"unexpected":"do-not-echo"}"#,
        Timeframe::DAY_1,
        SessionMode::Regular,
        0,
        i64::MAX,
    )
    .unwrap_err();
    assert!(matches!(err.kind, ErrorKind::Malformed(_)));
    assert!(!format!("{err:?}").contains("do-not-echo"));
}

#[test]
fn schwab_history_for_test_connection_reads_two_regular_daily_spy_bars() {
    let (rig, schwab, _, _) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Schwab, "local-access");
    let day = days_from_civil(2026, 12, 22);
    let bar = |d| json!({"datetime":d * 86_400_000i64 + 21_600_000,"open":22,"high":25.5,"low":21,"close":23.5,"volume":125000});
    rig.http.on(
        "/pricehistory?symbol=SPY",
        &json!({
            "symbol":"SPY", "empty":false, "candles":[bar(day-1),bar(day)]
        })
        .to_string(),
    );
    let stock = VenueSymbol::new(DataSource::Schwab, "SPY").in_session(SessionMode::Hours24);
    let rows = schwab
        .fetch_candles(&CandleRequest::latest(&stock, Timeframe::DAY_1, 2))
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].open_time, day * 86_400_000);
    assert_eq!(rows[1].close, 23.5);
    assert_eq!(rows[1].volume, 125000.0);
    let sent = rig.http.sent();
    assert_eq!(sent.len(), 1);
    let url = &sent[0].url;
    assert!(url.starts_with("https://api.schwabapi.com/marketdata/v1/pricehistory?symbol=SPY&periodType=year&frequencyType=daily&frequency=1&startDate="));
    assert!(url.contains("&endDate="));
    assert!(url.ends_with("&needExtendedHoursData=false&needPreviousClose=false"));
    assert!(!url.contains("&period="));
}

#[test]
fn schwab_offers_supported_minute_bars_and_keeps_class_shares_and_volumes_distinct() {
    let (rig, schwab, _, open) = feeds();
    let source = DataSource::Schwab;
    rig.credentials.save_equity_token(source, "mock-access");
    assert_eq!(
        schwab.search_tickers("brk.b").unwrap().hits[0].full_symbol,
        "BRK.B"
    );
    for minutes in [1, 5, 10, 15, 30] {
        let begin = open - minutes * MINUTE;
        let bar =
            json!({"datetime":begin, "open":22,"high":25.5,"low":21,"close":23.5,"volume":1370});
        rig.http.on(
            "pricehistory?symbol=BRK%2FB",
            &json!({
                "empty":false,"symbol":"BRK/B","candles":[bar]
            })
            .to_string(),
        );
        let stock = VenueSymbol::new(source, "BRK.B").in_session(SessionMode::Extended);
        let tf = Timeframe::parse(&format!("{minutes}m")).unwrap();
        let rows = schwab
            .fetch_candles(&CandleRequest::between(&stock, tf, begin, open, 1))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].close_time, open - 1);
        let requests = rig.http.sent();
        let sent = requests.last().unwrap();
        assert!(sent.url.contains(&format!(
            "&periodType=day&frequencyType=minute&frequency={minutes}&startDate="
        )));
        assert!(sent.url.contains("&needExtendedHoursData=true"));
        assert!(!sent.url.contains("mock-access"));
    }
    rig.http.on("quotes?symbols=BRK%2FB,AMD", &json!({
        "BRK/B":{"assetMainType":"EQUITY","symbol":"BRK/B","quote":{"lastPrice":23.5,"closePrice":23,"tradeTime":open,"totalVolume":1370}},
        "AMD":{"regular":{"regularMarketLastPrice":41.25},"quote":{"closePrice":40.5}},
        "OTHER":{"quote":{"lastPrice":100}}
    }).to_string());
    let quotes = schwab
        .fetch_quotes(
            Market::Spot,
            &["BRK.B", "AMD"].map(|t| QuoteRequest::plain(source, t)),
        )
        .unwrap()
        .outcome
        .quotes;
    assert_eq!(quotes.len(), 2);
    assert_eq!(quotes["BRK.B"].volume_24h, Some(1370.0));
    assert_eq!(quotes["AMD"].price, 41.25);
    assert!(quotes["AMD"].trade_time_unknown);
    let sent = rig.http.sent();
    let (directory, sent) = sent.iter().partition::<Vec<_>, _>(|request| {
        request
            .url
            .starts_with("https://www.nasdaqtrader.com/dynamic/SymDir/")
    });
    assert_eq!(directory.len(), 2);
    assert!(directory.iter().all(|request| request.headers.is_empty()));
    assert_eq!(sent.len(), 6);
    assert_eq!(
        sent[5].url,
        "https://api.schwabapi.com/marketdata/v1/quotes?symbols=BRK%2FB,AMD&fields=quote,regular"
    );
    assert!(
        sent.iter()
            .all(|request| request.headers[0].1 == "Bearer mock-access")
    );
}

#[test]
fn empty_history_is_distinct_from_invalid_prices_or_volume() {
    let decode = |body: &str| {
        wire::decode(
            DataSource::Schwab,
            body,
            Timeframe::DAY_1,
            SessionMode::Regular,
            0,
            i64::MAX,
        )
    };
    assert!(
        decode(r#"{"symbol":"SPY","empty":true,"candles":[]}"#)
            .unwrap()
            .is_empty()
    );
    for (close, volume) in [(23, -1), (30, 123)] {
        let response = json!({"candles":[{"datetime":1700000000000i64,"open":21,"high":25,"low":20,"close":close,"volume":volume}]});
        assert!(matches!(
            decode(&response.to_string()).unwrap_err().kind,
            ErrorKind::Malformed(_)
        ));
    }
}
