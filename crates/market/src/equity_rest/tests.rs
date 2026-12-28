use super::*;
use crate::ports::fakes::{FixedClock, Rig};
use crate::ports::http::Error;
use crate::venue::candles::{CandleRequest, CandleSource};
use crate::venue::quotes::QuoteRequest;
use local_charts_market_core::calendar::days_from_civil;
use local_charts_market_core::exchange::Market;
use local_charts_market_core::market::quote::VolumeKind;
use local_charts_market_core::market::session::{self, SessionMode};
use local_charts_market_core::{Timeframe, VenueSymbol};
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

#[test]
fn intraday_history_for_30m_through_12h_is_not_truncated_at_34_days() {
    let (rig, schwab, massive, open) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Schwab, "test-schwab");
    rig.credentials
        .save_equity_token(DataSource::Massive, "test-massive");
    let end_day = days_from_civil(2026, 12, 23);
    let mut schwab_bars = Vec::new();
    let mut massive_bars = Vec::new();
    for day in (end_day - 70)..=end_day {
        if !session::is_trading_day(day) {
            continue;
        }
        let mut t = session::open_ms(day);
        let close = session::close_ms(day);
        while t < close {
            schwab_bars.push(
                json!({"datetime":t,"open":100,"high":101,"low":99,"close":100.5,"volume":500}),
            );
            massive_bars.push(json!({"t":t,"o":100,"h":101,"l":99,"c":100.5,"v":500}));
            t += 30 * MINUTE;
        }
    }
    rig.http.on(
        "pricehistory?symbol=SPY",
        &json!({"symbol":"SPY","empty":false,"candles":schwab_bars}).to_string(),
    );
    rig.http.on(
        "/aggs/ticker/SPY/range/30/minute/",
        &json!({"status":"OK","results":massive_bars}).to_string(),
    );
    let day_ms = 86_400_000i64;
    let tf_4h = Timeframe::parse("4h").unwrap();
    for (source, feed) in [
        (DataSource::Schwab, &schwab as &dyn CandleSource),
        (DataSource::Massive, &massive as &dyn CandleSource),
    ] {
        let stock = VenueSymbol::new(source, "SPY").in_session(SessionMode::Regular);
        let rows = feed
            .fetch_candles(&CandleRequest::between(
                &stock,
                tf_4h,
                open - 65 * day_ms,
                open + MINUTE,
                60,
            ))
            .unwrap();
        assert!(
            open - rows.first().unwrap().open_time > 35 * day_ms,
            "{source:?} truncated 4h bars: {} rows",
            rows.len()
        );
    }
    let sent = rig.http.sent();
    let schwab_url = &sent
        .iter()
        .find(|r| r.url.contains("api.schwabapi.com"))
        .unwrap()
        .url;
    let schwab_start: i64 = schwab_url
        .split("startDate=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(open + MINUTE - schwab_start > 35 * day_ms, "{schwab_url}");
    let massive_url = &sent
        .iter()
        .find(|r| r.url.contains("api.massive.com"))
        .unwrap()
        .url;
    let massive_start: i64 = massive_url
        .split("/range/30/minute/")
        .nth(1)
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(open + MINUTE - massive_start > 35 * day_ms, "{massive_url}");
}

#[test]
fn quotes_report_market_closed_on_us_market_holidays() {
    let christmas = session::open_ms(days_from_civil(2026, 12, 25));
    let regular_day = session::open_ms(days_from_civil(2026, 12, 23));
    let schwab_row = json!({"quote":{"lastPrice":100.0,"closePrice":99.0,"tradeTime":christmas}});
    let massive_row =
        json!({"lastTrade":{"p":100.0,"t":christmas * 1_000_000},"prevDay":{"c":99.0}});
    for (massive, row) in [(false, &schwab_row), (true, &massive_row)] {
        assert!(
            quotes::snapshot(row, massive, christmas)
                .unwrap()
                .market_closed
        );
        assert!(
            !quotes::snapshot(row, massive, regular_day)
                .unwrap()
                .market_closed
        );
    }
}

#[test]
fn schwab_401_invalidates_cached_token_without_touching_massive() {
    use crate::ports::credentials::Credentials;
    let (rig, schwab, massive, _) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Schwab, "stale-schwab");
    rig.credentials
        .save_equity_token(DataSource::Massive, "keep-massive");
    rig.http.fail("api.schwabapi.com", Error::Status(401));
    rig.http.fail("api.massive.com", Error::Status(401));
    let schwab_stock = VenueSymbol::new(DataSource::Schwab, "SPY");
    let massive_stock = VenueSymbol::new(DataSource::Massive, "SPY");
    assert_eq!(
        schwab
            .fetch_candles(&CandleRequest::latest(&schwab_stock, Timeframe::DAY_1, 1))
            .unwrap_err()
            .kind,
        ErrorKind::Unauthorized
    );
    assert_eq!(
        rig.credentials
            .equity_token(DataSource::Schwab)
            .unwrap_err()
            .kind,
        ErrorKind::MissingKey
    );
    assert_eq!(
        massive
            .fetch_candles(&CandleRequest::latest(&massive_stock, Timeframe::DAY_1, 1))
            .unwrap_err()
            .kind,
        ErrorKind::Unauthorized
    );
    assert_eq!(
        rig.credentials.equity_token(DataSource::Massive).unwrap(),
        "keep-massive"
    );
}

#[test]
fn massive_error_statuses_in_quote_envelope_are_not_malformed() {
    let (rig, _, massive, _) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Massive, "test-massive");
    for (status, expected) in [
        ("NOT_AUTHORIZED", ErrorKind::NotInPlan),
        ("UNAUTHORIZED", ErrorKind::Unauthorized),
        ("RATE_LIMITED", ErrorKind::RateLimited),
        ("ERROR", ErrorKind::Refused(None)),
    ] {
        rig.http.on(
            "tickers=AAPL",
            &json!({"status": status, "error": "hidden"}).to_string(),
        );
        let err = massive
            .fetch_quotes(
                Market::Spot,
                &[QuoteRequest::plain(DataSource::Massive, "AAPL")],
            )
            .unwrap_err();
        assert_eq!(err.kind, expected, "{status}");
    }
}

#[test]
fn mixed_massive_batches_keep_successes_and_stop_on_account_failures() {
    for (status, kind, stop) in [
        (403, ErrorKind::NotInPlan, false),
        (429, ErrorKind::RateLimited, true),
        (401, ErrorKind::Unauthorized, true),
    ] {
        let (rig, _, massive, open) = feeds();
        rig.credentials
            .save_equity_token(DataSource::Massive, "test-massive");
        rig.http.on("tickers=AAPL", &json!({
            "status": "DELAYED", "tickers": [
                {"ticker": "AAPL", "lastTrade": {"p": 123.0, "t": open * 1_000_000}, "day": {"v": 0}},
                {"ticker": "C:EURUSD", "lastTrade": {"p": 100.0}}
            ]
        }).to_string());
        rig.http.fail("tickers=C:EURUSD", Error::Status(status));
        if !stop {
            rig.http.on(
                "ticker.any_of=I:SPX",
                &json!({
                    "status": "OK", "results": [{"ticker": "I:SPX", "timeframe": "DELAYED",
                        "session": {"close": 6210.0}, "last_updated": open * 1_000_000}]
                })
                .to_string(),
            );
        }
        let outcome = massive
            .fetch_quotes(
                Market::Spot,
                &["AAPL", "C:EURUSD", "I:SPX"].map(|s| QuoteRequest::plain(DataSource::Massive, s)),
            )
            .unwrap()
            .outcome;
        let stock = &outcome.quotes["AAPL"];
        assert!(stock.delayed);
        assert_eq!(stock.timestamp_ms, Some(open));
        assert_eq!(stock.volume_24h, Some(0.0));
        assert_eq!(stock.volume_kind, Some(VolumeKind::Shares));
        assert!(!outcome.quotes.contains_key("C:EURUSD"));
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].1.kind, kind);
        if stop {
            assert_eq!(rig.http.sent().len(), 2);
            assert_eq!(outcome.failed[0].0, ["C:EURUSD", "I:SPX"]);
        } else {
            assert_eq!(rig.http.sent().len(), 3);
            assert_eq!(outcome.failed[0].0, ["C:EURUSD"]);
            let index = &outcome.quotes["I:SPX"];
            assert!(index.delayed && index.trade_time_unknown);
            assert_eq!(index.timestamp_ms, None);
            assert_eq!(index.price, 6210.0);
        }
    }
}

#[test]
fn a_quote_update_cannot_timestamp_a_different_price() {
    let (_, _, _, open) = feeds();
    for (massive, row) in [
        (
            true,
            json!({"day":{"c":42.0},"lastQuote":{"t":open * 1_000_000}}),
        ),
        (
            true,
            json!({"lastTrade":{"p":42.0},"lastQuote":{"t":open * 1_000_000}}),
        ),
        (
            true,
            json!({"day":{"c":42.0},"lastTrade":{"t":open * 1_000_000}}),
        ),
        (
            false,
            json!({"regular":{"regularMarketLastPrice":42.0},"quote":{"tradeTime":open}}),
        ),
        (false, json!({"quote":{"mark":42.0,"quoteTime":open}})),
        (
            false,
            json!({"quote":{"bidPrice":41.0,"askPrice":43.0,"quoteTime":open}}),
        ),
    ] {
        let quote = quotes::snapshot(&row, massive, open).unwrap();
        assert_eq!(quote.price, 42.0);
        assert!(quote.trade_time_unknown);
        assert_eq!(quote.timestamp_ms, None);
        assert_eq!((quote.volume_24h, quote.volume_kind), (None, None));
    }
}

#[test]
fn schwab_regular_fallback_preserves_trade_time() {
    let (_, _, _, open) = feeds();
    let row = json!({
        "regular": {"regularMarketLastPrice": 41.25, "regularMarketTradeTime": open},
        "quote": {"closePrice": 40.5, "tradeTime": open + MINUTE},
        "realtime": false
    });
    let quote = quotes::snapshot(&row, false, open).unwrap();
    assert_eq!(quote.price, 41.25);
    assert_eq!(quote.timestamp_ms, Some(open));
    assert!(!quote.trade_time_unknown);
    assert!(quote.delayed);
}

#[test]
fn class_share_slashes_and_hyphens_find_dotted_listings_without_breaking_hyphenated_names() {
    let (rig, schwab, _, _) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Schwab, "test-schwab");
    rig.http.on(
        "nasdaqlisted.txt",
        "Symbol|Security Name|Market Category|Test Issue|Financial Status|Round Lot Size|ETF|NextShares\nKO|The Coca-Cola Company|Q|N|N|100|N|N\nFile Creation Time: 1209202607:00|||||||\n",
    );
    rig.http.on(
        "otherlisted.txt",
        "ACT Symbol|Security Name|Exchange|CQS Symbol|ETF|Round Lot Size|Test Issue|NASDAQ Symbol\nBRK.B|Berkshire Hathaway Inc. Class B|N|BRK.B|N|100|N|BRK.B\nFile Creation Time: 1209202607:00|||||||\n",
    );
    for typed in ["BRK/B", "brk-b", "BRK.B"] {
        let hits = schwab.search_tickers(typed).unwrap().hits;
        assert_eq!(hits[0].full_symbol, "BRK.B", "{typed}");
    }
    let name_hits = schwab.search_tickers("Coca-Cola").unwrap().hits;
    assert_eq!(name_hits[0].full_symbol, "KO");
}

#[test]
fn quotes_skip_invalid_tickers_and_record_schwab_invalid_symbols_without_aborting_batch() {
    let (rig, schwab, massive, open) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Schwab, "test");
    rig.credentials
        .save_equity_token(DataSource::Massive, "test");
    rig.http.on(
        "quotes?symbols=NVDA,AMD",
        &json!({
            "NVDA": {"quote": {"lastPrice": 120.0, "closePrice": 118.0, "tradeTime": open}},
            "errors": {"invalidSymbols": ["AMD"]}
        })
        .to_string(),
    );
    let schwab_fetched = schwab
        .fetch_quotes(
            Market::Spot,
            &["NVDA", "BAD!TICKER", "AMD"].map(|s| QuoteRequest::plain(DataSource::Schwab, s)),
        )
        .unwrap();
    assert_eq!(schwab_fetched.outcome.quotes["NVDA"].price, 120.0);
    assert!(schwab_fetched.outcome.rejected.contains("BAD!TICKER"));
    assert!(schwab_fetched.outcome.rejected.contains("AMD"));
    rig.http.on(
        "tickers=NVDA",
        &json!({"tickers": [{"ticker": "NVDA", "lastTrade": {"p": 120.0, "t": open * 1_000_000}}]})
            .to_string(),
    );
    let massive_fetched = massive
        .fetch_quotes(
            Market::Spot,
            &["NVDA", "BAD!TICKER"].map(|s| QuoteRequest::plain(DataSource::Massive, s)),
        )
        .unwrap();
    assert_eq!(massive_fetched.outcome.quotes["NVDA"].price, 120.0);
    assert!(massive_fetched.outcome.rejected.contains("BAD!TICKER"));
    assert_eq!(
        schwab
            .fetch_quotes(
                Market::Spot,
                &[QuoteRequest::plain(DataSource::Schwab, "BAD!TICKER")]
            )
            .unwrap_err()
            .kind,
        ErrorKind::UnknownSymbol
    );
}

#[test]
fn schwab_and_massive_support_futures_indices_forex_and_crypto() {
    let (rig, schwab, massive, open) = feeds();
    rig.credentials
        .save_equity_token(DataSource::Schwab, "test-schwab");
    rig.credentials
        .save_equity_token(DataSource::Massive, "test-massive");

    // Search finds futures (with or without `/`), indices, forex, and crypto.
    assert_eq!(
        schwab.search_tickers("/mes").unwrap().hits[0].full_symbol,
        "/MES"
    );
    assert_eq!(
        schwab.search_tickers("mes").unwrap().hits[0].full_symbol,
        "/MES"
    );
    assert_eq!(
        schwab.search_tickers("mes1!").unwrap().hits[0].full_symbol,
        "/MES"
    );
    assert_eq!(
        schwab.search_tickers("$spx").unwrap().hits[0].full_symbol,
        "$SPX"
    );
    assert_eq!(
        schwab.search_tickers("EUR/USD").unwrap().hits[0].full_symbol,
        "EUR/USD"
    );
    assert_eq!(
        massive.search_tickers("I:SPX").unwrap().hits[0].full_symbol,
        "I:SPX"
    );
    assert_eq!(
        massive.search_tickers("C:EURUSD").unwrap().hits[0].full_symbol,
        "C:EURUSD"
    );
    assert_eq!(
        massive.search_tickers("X:BTCUSD").unwrap().hits[0].full_symbol,
        "X:BTCUSD"
    );

    // Schwab /MES bars encode `%2FMES`, pass `needExtendedHoursData=true`, and keep overnight bars.
    let overnight = open - 6 * 60 * MINUTE;
    rig.http.on(
        "pricehistory?symbol=%2FMES",
        &json!({
            "empty": false,
            "candles": [
                {"datetime": overnight, "open": 6050.0, "high": 6055.0, "low": 6048.0, "close": 6052.0, "volume": 1200}
            ]
        })
        .to_string(),
    );
    let mes = VenueSymbol::new(DataSource::Schwab, "/MES");
    let mes_bars = schwab
        .fetch_candles(&CandleRequest::between(
            &mes,
            Timeframe::MINUTE_5,
            overnight,
            overnight + 5 * MINUTE,
            1,
        ))
        .unwrap();
    assert_eq!(mes_bars.len(), 1);
    assert_eq!(mes_bars[0].open_time, overnight);
    assert!(
        rig.http
            .sent()
            .last()
            .unwrap()
            .url
            .contains("needExtendedHoursData=true")
    );

    // Schwab quotes preserve `/MES` and `EUR/USD` and support bid/ask midpoint fallback.
    rig.http.on(
        "quotes?symbols=%2FMES,EUR%2FUSD",
        &json!({
            "/MES": {"quote": {"lastPrice": 6052.5, "closePrice": 6040.0, "tradeTime": open, "totalVolume": 0}},
            "EUR/USD": {"quote": {"bidPrice": 1.0848, "askPrice": 1.0852, "closePrice": 1.0830, "quoteTime": open, "totalVolume": 100}}
        })
        .to_string(),
    );
    let sq = schwab
        .fetch_quotes(
            Market::Spot,
            &["/MES", "EUR/USD"].map(|s| QuoteRequest::plain(DataSource::Schwab, s)),
        )
        .unwrap()
        .outcome
        .quotes;
    assert_eq!(sq["/MES"].price, 6052.5);
    assert_eq!(sq["/MES"].volume_24h, Some(0.0));
    assert_eq!(sq["/MES"].volume_kind, Some(VolumeKind::Contracts));
    assert!(sq["EUR/USD"].trade_time_unknown);
    assert_eq!(sq["EUR/USD"].volume_kind, None);
    assert!((sq["EUR/USD"].price - 1.0850).abs() < 1e-6);

    // Massive index bars omit volume (`None` -> `NaN`) and quotes route per asset class.
    rig.http.on(
        "/aggs/ticker/I:SPX/range/1/day/",
        &json!({
            "status": "OK",
            "results": [{"t": open, "o": 6000.0, "h": 6020.0, "l": 5990.0, "c": 6010.0}]
        })
        .to_string(),
    );
    let spx = VenueSymbol::new(DataSource::Massive, "I:SPX");
    let spx_bars = massive
        .fetch_candles(&CandleRequest::latest(&spx, Timeframe::DAY_1, 1))
        .unwrap();
    assert_eq!(spx_bars.len(), 1);
    assert!(spx_bars[0].volume.is_nan());

    rig.http.on(
        "markets/forex/tickers?tickers=C:EURUSD",
        &json!({"tickers": [{"ticker": "C:EURUSD", "lastQuote": {"b": 1.0848, "a": 1.0852, "t": open * 1_000_000}, "day": {"c": 1.0841, "v": 12}, "prevDay": {"c": 1.0830}}]}).to_string(),
    );
    rig.http.on(
        "markets/crypto/tickers?tickers=X:BTCUSD",
        &json!({"tickers": [{"ticker": "X:BTCUSD", "lastTrade": {"p": 95000.0, "t": open * 1_000_000}, "day": {"v": 3.5}, "prevDay": {"c": 94000.0}}]}).to_string(),
    );
    rig.http.on(
        "/v3/snapshot/indices?ticker.any_of=I:SPX",
        &json!({"results": [{"ticker": "I:SPX", "value": 6012.5, "session": {"previous_close": 6000.0}}]}).to_string(),
    );
    let mq = massive
        .fetch_quotes(
            Market::Spot,
            &["C:EURUSD", "X:BTCUSD", "I:SPX"].map(|s| QuoteRequest::plain(DataSource::Massive, s)),
        )
        .unwrap()
        .outcome
        .quotes;
    assert!((mq["C:EURUSD"].price - 1.0850).abs() < 1e-6);
    assert!(mq["C:EURUSD"].trade_time_unknown);
    assert_eq!(mq["C:EURUSD"].volume_kind, None);
    assert_eq!(mq["X:BTCUSD"].price, 95000.0);
    assert_eq!(mq["X:BTCUSD"].volume_kind, Some(VolumeKind::Base));
    assert_eq!(mq["X:BTCUSD"].volume_24h, Some(3.5));
    assert_eq!(mq["I:SPX"].price, 6012.5);
}
