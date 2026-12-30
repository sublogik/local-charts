//! Interactive Brokers' venue against a fake program: the questions it asks and how it reads
//! the answers.

use super::Ibkr;
use crate::error::ErrorKind;
use crate::ports::fakes::{GatewayAsked, Rig};
use crate::ports::gateway::{
    Bar, BarFeed, Error, MarketDataKind, OptionMark, Price, PriceBasis, Priced, Share, Stamp,
};
use crate::venue::candles::{CandleRequest, CandleSource};
use crate::venue::options::{OptionChains, OptionQuote};
use crate::venue::quotes::{QuoteRequest, QuoteSource};
use crate::venue::search::{NAME_SEPARATOR, SymbolSearch};
use local_charts_market_core::exchange::Market;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Timeframe, VenueSymbol};

const MINUTE: i64 = 60_000;
/// 09:30 New York on Friday 2026-11-13, the session's open.
const OPEN: i64 = 1_794_580_200_000;
/// Friday 2026-11-13 as days since 1970.
const FRIDAY: i64 = 20_770;
const DAY_MS: i64 = 86_400_000;

fn venue(rig: &Rig) -> Ibkr {
    Ibkr::new(&rig.context())
}

fn symbol(text: &str) -> VenueSymbol {
    VenueSymbol::new(DataSource::Ibkr, text)
}

fn bar(stamp: Stamp, price: f64) -> Bar {
    Bar {
        stamp,
        open: price,
        high: price + 1.0,
        low: price - 1.0,
        close: price + 0.5,
        volume: Some(100.0),
    }
}

fn minute_bars(first_ms: i64, step_minutes: i64, count: usize) -> Vec<Bar> {
    (0..count)
        .map(|index| {
            bar(
                Stamp::Instant(first_ms + index as i64 * step_minutes * MINUTE),
                100.0 + index as f64,
            )
        })
        .collect()
}

fn share(ticker: &str, name: &str, exchange: &str, currency: &str, fund: bool) -> Share {
    Share {
        con_id: 101,
        kind: local_charts_market_core::market::ibkr_listing::Kind::Stock,
        ticker: ticker.to_owned(),
        name: name.to_owned(),
        exchange: exchange.to_owned(),
        currency: currency.to_owned(),
        fund,
        future: None,
    }
}

#[test]
fn the_newest_minute_bars_are_asked_by_the_name_tws_writes_and_come_back_as_candles() {
    let rig = Rig::new();
    rig.gateway.answer_bars(minute_bars(OPEN, 1, 3));
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::latest(
            &symbol("BRK.B"),
            Timeframe::MINUTE_1,
            3,
        ))
        .unwrap();
    // A share class is a dot in the app and a space to TWS.
    assert_eq!(
        rig.gateway.asked()[0],
        GatewayAsked::Bars {
            feed: BarFeed::Regular,
            ticker: "BRK B".to_owned(),
            length: Timeframe::MINUTE_1,
            before_ms: None,
            // The session's grid asks for three times the bars the chart shows.
            count: 9,
        }
    );
    assert_eq!(
        candles
            .iter()
            .map(|candle| candle.open_time)
            .collect::<Vec<_>>(),
        [OPEN, OPEN + MINUTE, OPEN + 2 * MINUTE]
    );
    assert_eq!(candles[0].close_time, OPEN + MINUTE - 1);
    assert_eq!(
        (candles[0].open, candles[0].close, candles[0].volume),
        (100.0, 100.5, 100.0)
    );
}

#[test]
fn session_choice_controls_both_feeds_and_the_grid_for_live_and_paged_bars() {
    // Thursday evening through Friday close in New York. The two feeds overlap at 21:00.
    let start = OPEN - 810 * MINUTE;
    for (session, first, last) in [
        (SessionMode::Regular, 27, 39),
        (SessionMode::Extended, 16, 47),
        (SessionMode::Hours23, 2, 47),
        (SessionMode::Hours24, 0, 47),
    ] {
        for latest in [true, false] {
            let rig = Rig::new();
            rig.gateway
                .answer_bars(minute_bars(start + 60 * MINUTE, 30, 46));
            if session == SessionMode::Hours24 {
                rig.gateway.answer_bars(minute_bars(start, 30, 3));
            }
            let ticker = symbol("NVDA").in_session(session);
            let request = if latest {
                CandleRequest::latest(&ticker, Timeframe::MINUTE_30, 48)
            } else {
                CandleRequest::between(&ticker, Timeframe::MINUTE_30, start, start + DAY_MS, 48)
            };
            let rows = venue(&rig).fetch_candles(&request).unwrap();
            assert_eq!(rows.len() as i64, last - first + 1, "{session:?}");
            assert_eq!(rows[0].open_time, start + first * 30 * MINUTE);
            assert_eq!(rows.last().unwrap().open_time, start + last * 30 * MINUTE);
            let asked = rig.gateway.asked();
            assert_eq!(
                asked.len(),
                if session == SessionMode::Hours24 {
                    2
                } else {
                    1
                }
            );
            let expected = if session.is_regular() {
                BarFeed::Regular
            } else {
                BarFeed::Extended
            };
            assert!(matches!(asked[0], GatewayAsked::Bars { feed, .. } if feed == expected));
            if session == SessionMode::Hours24 {
                assert!(matches!(
                    asked[1],
                    GatewayAsked::Bars {
                        feed: BarFeed::Overnight,
                        ..
                    }
                ));
                assert_eq!(rows[2].open, 100.0, "SMART takes precedence");
                assert_eq!(rows[2].volume, 100.0, "count overlapping volume once");
            }
        }
    }
}

#[test]
fn a_quiet_venue_does_not_hide_valid_bars_and_an_overnight_refusal_is_not_a_quiet_venue() {
    let request = symbol("AAPL").in_session(SessionMode::Hours24);
    let latest = CandleRequest::latest(&request, Timeframe::MINUTE_1, 2);
    let rejection = |code, message: &str| Error::Refused {
        code,
        message: message.into(),
    };
    let empty = || rejection(162, "HMDS query returned no data");
    let night = OPEN - 810 * MINUTE;
    let rig = Rig::new();
    rig.gateway
        .fail_bars(empty())
        .answer_bars(minute_bars(night, 1, 1));
    assert_eq!(
        venue(&rig).fetch_candles(&latest).unwrap()[0].open_time,
        night
    );
    let rig = Rig::new();
    rig.gateway
        .answer_bars(minute_bars(OPEN, 1, 1))
        .fail_bars(empty());
    assert_eq!(
        venue(&rig).fetch_candles(&latest).unwrap()[0].open_time,
        OPEN
    );
    for (reason, expected) in [
        (
            rejection(200, "No security definition"),
            ErrorKind::OvernightUnavailable,
        ),
        (
            rejection(162, "No permissions"),
            ErrorKind::OvernightUnavailable,
        ),
        (
            rejection(354, "Not subscribed"),
            ErrorKind::OvernightUnavailable,
        ),
        (rejection(162, "pacing violation"), ErrorKind::RateLimited),
        (Error::Disconnected, ErrorKind::SignedOut),
    ] {
        let rig = Rig::new();
        rig.gateway
            .answer_bars(minute_bars(OPEN, 1, 1))
            .fail_bars(reason);
        assert_eq!(
            venue(&rig).fetch_candles(&latest).unwrap_err().kind,
            expected
        );
        assert_eq!(rig.gateway.asked().len(), 2);
    }
    let rig = Rig::new();
    rig.gateway.fail_bars(rejection(354, "SMART denied"));
    assert_eq!(
        venue(&rig).fetch_candles(&latest).unwrap_err().kind,
        ErrorKind::NotInPlan
    );
    assert_eq!(rig.gateway.asked().len(), 1);
}

#[test]
fn overnight_buckets_fold_from_the_evening_and_daily_prices_stay_regular() {
    let rig = Rig::new();
    let start = OPEN - 810 * MINUTE;
    let ticker = symbol("NVDA").in_session(SessionMode::Hours24);
    rig.gateway
        .answer_bars(minute_bars(start + 60 * MINUTE, 30, 6));
    rig.gateway.answer_bars(minute_bars(start, 30, 2));
    let rows = venue(&rig)
        .fetch_candles(&CandleRequest::latest(&ticker, Timeframe::HOUR_1, 4))
        .unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].open_time, start);
    assert_eq!(rows[0].volume, 200.0);
    rig.gateway.answer_bars(vec![bar(Stamp::Day(FRIDAY), 10.0)]);
    let _ = venue(&rig)
        .fetch_candles(&CandleRequest::latest(&ticker, Timeframe::DAY_1, 1))
        .unwrap();
    assert!(matches!(
        rig.gateway.asked().last(),
        Some(GatewayAsked::Bars {
            feed: BarFeed::Regular,
            ..
        })
    ));
}

#[test]
fn extended_days_start_where_the_program_has_extended_hours_for_every_share() {
    let share = symbol("AAPL").in_session(SessionMode::ExtendedDays);
    // The last trading dates of 2006 and the first of 2007.
    let days = [13_510, 13_511, 13_516, 13_517];
    let rig = Rig::new();
    rig.gateway
        .answer_bars(days.map(|day| bar(Stamp::Day(day), 10.0)).to_vec());
    let page = CandleRequest::between(&share, Timeframe::DAY_1, 0, 13_518 * DAY_MS, 4);
    let candles = venue(&rig).fetch_candles(&page).unwrap();
    // A regular bar answered in their place is not one of them.
    assert_eq!(
        candles
            .iter()
            .map(|c| c.open_time / DAY_MS)
            .collect::<Vec<_>>(),
        days[2..]
    );
    assert!(matches!(
        rig.gateway.asked()[0],
        GatewayAsked::Bars {
            feed: BarFeed::Extended,
            length: Timeframe::DAY_1,
            ..
        }
    ));
    // Before that there is nothing to ask for.
    let asked = rig.gateway.asked().len();
    let earlier = CandleRequest::between(&share, Timeframe::DAY_1, 0, 13_514 * DAY_MS, 4);
    assert!(
        venue(&rig)
            .fetch_candles(&earlier)
            .map_or(true, |candles| candles.is_empty())
    );
    assert_eq!(rig.gateway.asked().len(), asked);
}

#[test]
fn a_day_is_put_at_the_utc_midnight_of_its_trading_date() {
    let rig = Rig::new();
    rig.gateway.answer_bars(vec![
        bar(Stamp::Day(FRIDAY - 1), 10.0),
        bar(Stamp::Day(FRIDAY), 11.0),
    ]);
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::latest(&symbol("AAPL"), Timeframe::DAY_1, 2))
        .unwrap();
    assert_eq!(candles[1].open_time, FRIDAY * DAY_MS);
    assert_eq!(candles[1].close_time, (FRIDAY + 1) * DAY_MS - 1);
}

#[test]
fn a_length_it_does_not_serve_itself_folds_from_the_half_hours_of_the_session() {
    let rig = Rig::new();
    // Eight half hours from the open are four hours (09:30, 10:30, 11:30, 12:30); the newest two
    // are asked for.
    rig.gateway.answer_bars(minute_bars(OPEN, 30, 8));
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::latest(
            &symbol("AAPL"),
            Timeframe::HOUR_1,
            2,
        ))
        .unwrap();
    assert!(matches!(
        rig.gateway.asked()[0],
        GatewayAsked::Bars {
            length: Timeframe::MINUTE_30,
            ..
        }
    ));
    assert_eq!(
        candles
            .iter()
            .map(|candle| candle.open_time)
            .collect::<Vec<_>>(),
        [OPEN + 120 * MINUTE, OPEN + 180 * MINUTE]
    );
    // The hour is its two half hours: the first's open, the second's close, the volumes added.
    assert_eq!(candles[0].open, 104.0);
    assert_eq!(candles[0].close, 105.5);
    assert_eq!(candles[0].volume, 200.0);
}

#[test]
fn an_older_page_asks_for_the_bars_before_what_is_held_and_keeps_only_those() {
    let rig = Rig::new();
    // The program answers more than was asked, and some of it not older than the cursor.
    rig.gateway.answer_bars(minute_bars(OPEN, 1, 6));
    let page = venue(&rig)
        .fetch_candles(&CandleRequest::between(
            &symbol("AAPL"),
            Timeframe::MINUTE_1,
            0,
            OPEN + 4 * MINUTE,
            3,
        ))
        .unwrap();
    assert!(matches!(
        rig.gateway.asked()[0],
        GatewayAsked::Bars {
            before_ms: Some(before),
            ..
        } if before == OPEN + 4 * MINUTE
    ));
    // The newest three that open before the cursor.
    assert_eq!(
        page.iter()
            .map(|candle| candle.open_time)
            .collect::<Vec<_>>(),
        [OPEN + MINUTE, OPEN + 2 * MINUTE, OPEN + 3 * MINUTE]
    );
}

#[test]
fn a_short_page_is_the_start_of_the_history_and_no_data_before_it_is_not_a_failure() {
    let rig = Rig::new();
    rig.gateway.answer_bars(minute_bars(OPEN, 1, 2));
    let page = venue(&rig)
        .fetch_candles(&CandleRequest::between(
            &symbol("AAPL"),
            Timeframe::MINUTE_1,
            0,
            OPEN + 5 * MINUTE,
            10,
        ))
        .unwrap();
    // Two bars of ten asked for: nothing is asked for again.
    assert_eq!(page.len(), 2);
    assert_eq!(rig.gateway.asked().len(), 1);

    let rig = Rig::new();
    rig.gateway.fail_bars(Error::Refused {
        code: 162,
        message: "Historical Market Data Service error message:HMDS query returned no data"
            .to_owned(),
    });
    let older = venue(&rig)
        .fetch_candles(&CandleRequest::between(
            &symbol("AAPL"),
            Timeframe::MINUTE_1,
            0,
            OPEN,
            10,
        ))
        .unwrap();
    assert!(older.is_empty());
}

#[test]
fn what_the_program_refuses_is_told_by_kind() {
    let kind = |error: Error| {
        let rig = Rig::new();
        rig.gateway.fail_bars(error);
        venue(&rig)
            .fetch_candles(&CandleRequest::latest(&symbol("AAPL"), Timeframe::DAY_1, 3))
            .unwrap_err()
            .kind
    };
    let refused = |code, message: &str| Error::Refused {
        code,
        message: message.to_owned(),
    };
    assert_eq!(
        kind(refused(200, "No security definition has been found")),
        ErrorKind::UnknownSymbol
    );
    assert_eq!(
        kind(refused(354, "Requested market data is not subscribed")),
        ErrorKind::NotInPlan
    );
    assert_eq!(
        kind(refused(
            10167,
            "Requested market data is not subscribed. Displaying delayed"
        )),
        ErrorKind::NotInPlan
    );
    assert_eq!(
        kind(refused(
            162,
            "Historical Market Data Service error message: pacing violation"
        )),
        ErrorKind::RateLimited
    );
    assert_eq!(
        kind(refused(
            162,
            "Historical Market Data Service error message:HMDS query returned no data"
        )),
        ErrorKind::NoData
    );
    assert_eq!(
        kind(refused(321, "Error validating request")),
        ErrorKind::Refused(Some("Error validating request".to_owned()))
    );
    assert_eq!(
        kind(Error::NotRunning("127.0.0.1:7497".to_owned())),
        ErrorKind::NotListening
    );
    assert_eq!(kind(Error::Disconnected), ErrorKind::SignedOut);
    assert_eq!(kind(Error::TimedOut), ErrorKind::Interrupted);
    // The program is started and signed in by the person, so a later round may find it.
    let rig = Rig::new();
    rig.gateway.fail_bars(Error::NotRunning(String::new()));
    let error = venue(&rig)
        .fetch_candles(&CandleRequest::latest(&symbol("AAPL"), Timeframe::DAY_1, 3))
        .unwrap_err();
    assert!(error.is_transient());
    assert_eq!(error.kind.scope(), crate::error::Scope::Source);
}

#[test]
fn a_large_broker_family_keeps_all_months_and_the_continuous_identity() {
    use crate::venue::search::{Cut, Order};
    use local_charts_market_core::market::ibkr_listing::{FutureExpiry, Kind};
    let rig = Rig::new();
    let rows: Vec<_> = (0..=200)
        .map(|n| {
            let mut listing = share("MES", "E-mini", "CME", "USD", false);
            let continuous = n == 0;
            listing.con_id = n.max(1);
            listing.kind = if continuous {
                Kind::ContinuousFuture
            } else {
                Kind::Future
            };
            listing.future = Some(FutureExpiry {
                root: "MES".to_owned(),
                month: Some(202703),
                expiry: Some(20270319),
                continuous,
            });
            listing
        })
        .collect();
    rig.gateway.answer_shares(rows);
    let found = venue(&rig).search_tickers("MES").unwrap();
    assert_eq!(found.order, Order::Answered);
    assert_eq!(found.cut, Cut::All);
    assert_eq!(found.hits.len(), 201);
    assert_eq!(found.hits[0].full_symbol, "MES@CME.USD.CONTFUT.1");
    assert_eq!(found.hits[1].full_symbol, "MES@CME.USD.FUT.1");
    assert!(found.hits[0].future.as_ref().unwrap().continuous);
}

#[test]
fn a_search_distinguishes_foreign_and_domestic_listings_and_marks_the_funds() {
    let rig = Rig::new();
    rig.gateway.answer_shares(vec![
        share("AAPL", "APPLE INC", "NASDAQ", "USD", false),
        share("SPY", "SPDR S&P 500 ETF TRUST", "ARCA", "USD", true),
        share("BRK B", "BERKSHIRE HATHAWAY INC-CL B", "NYSE", "USD", false),
        // A user can choose each venue independently.
        share("AAPL", "APPLE INC", "MEXI", "MXN", false),
        share("APC", "APPLE INC", "IBIS", "EUR", false),
        share("APLE", "APPLE HOSPITALITY", "PINK", "USD", false),
        share("000660", "SK HYNIX", "KRX", "KRW", false),
    ]);
    let found = venue(&rig).search_tickers(" apple ").unwrap();
    assert_eq!(
        rig.gateway.asked(),
        [GatewayAsked::Search("apple".to_owned())]
    );
    let hits: Vec<_> = found
        .hits
        .iter()
        .map(|hit| (hit.symbol.as_str(), hit.full_symbol.as_str(), hit.etf))
        .collect();
    assert_eq!(
        hits,
        [
            // The names are as the program lists them, in capitals.
            (&*format!("AAPL{NAME_SEPARATOR}APPLE INC"), "AAPL", false),
            (
                &*format!("SPY{NAME_SEPARATOR}SPDR S&P 500 ETF TRUST"),
                "SPY",
                true
            ),
            (
                &*format!("BRK.B{NAME_SEPARATOR}BERKSHIRE HATHAWAY INC-CL B"),
                "BRK.B",
                false
            ),
            (
                &*format!("AAPL{NAME_SEPARATOR}APPLE INC · MEXI · MXN"),
                "AAPL@MEXI.MXN.101",
                false
            ),
            (
                &*format!("APC{NAME_SEPARATOR}APPLE INC · IBIS · EUR"),
                "APC@IBIS.EUR.101",
                false
            ),
            (
                &*format!("APLE{NAME_SEPARATOR}APPLE HOSPITALITY · PINK · USD"),
                "APLE@PINK.USD.101",
                false
            ),
            (
                &*format!("000660{NAME_SEPARATOR}SK HYNIX · KRX · KRW"),
                "000660@KRX.KRW.101",
                false
            ),
        ]
    );
    assert!(found.hits.iter().all(|hit| hit.source == DataSource::Ibkr));
}

#[test]
fn a_class_share_is_searched_as_the_program_spells_it_whatever_the_person_typed() {
    for (typed, asked) in [("BRK.B", "BRK B"), ("brk-b", "brk b"), (" BRK/B ", "BRK B")] {
        let rig = Rig::new();
        rig.gateway.answer_shares(vec![share(
            "BRK B",
            "BERKSHIRE HATHAWAY INC-CL B",
            "NYSE",
            "USD",
            false,
        )]);
        let found = venue(&rig).search_tickers(typed).unwrap();
        assert_eq!(
            rig.gateway.asked(),
            [GatewayAsked::Search(asked.to_owned())],
            "{typed}"
        );
        assert_eq!(found.hits[0].full_symbol, "BRK.B");
    }
}

#[test]
fn an_empty_search_asks_the_program_nothing() {
    let rig = Rig::new();
    assert!(venue(&rig).search_tickers("  ").unwrap().hits.is_empty());
    assert!(rig.gateway.asked().is_empty());
}

#[test]
fn a_watchlist_round_is_one_question_and_a_share_without_a_price_is_left_out() {
    let rig = Rig::new();
    rig.gateway.answer_prices(vec![
        Price {
            ticker: "AAPL".to_owned(),
            last: 200.0,
            bid: Some(199.99),
            ask: Some(200.02),
            previous_close: Some(198.0),
            trade_at_ms: Some(OPEN),
            received_at_ms: OPEN,
            closed: false,
            data_kind: MarketDataKind::Realtime,
            basis: PriceBasis::Trade,
        },
        Price {
            ticker: "BRK B".to_owned(),
            last: 450.0,
            bid: None,
            ask: None,
            previous_close: None,
            trade_at_ms: Some(OPEN),
            received_at_ms: OPEN,
            closed: true,
            data_kind: MarketDataKind::Frozen,
            basis: PriceBasis::Trade,
        },
    ]);
    let requests =
        ["AAPL", "BRK.B", "NOPE"].map(|text| QuoteRequest::plain(DataSource::Ibkr, text));
    let fetched = venue(&rig).fetch_quotes(Market::Spot, &requests).unwrap();
    assert_eq!(
        rig.gateway.asked(),
        [GatewayAsked::Prices(vec![
            "AAPL".to_owned(),
            "BRK B".to_owned(),
            "NOPE".to_owned()
        ])]
    );
    let quotes = fetched.outcome.quotes;
    assert_eq!(quotes.len(), 2);
    assert_eq!(quotes["AAPL"].price, 200.0);
    let snapshot = quotes["AAPL"].broker_levels.as_deref().unwrap();
    assert_eq!((snapshot.bid, snapshot.ask), (Some(199.99), Some(200.02)));
    assert_eq!(snapshot.previous_close, Some(198.0));
    assert!(quotes["AAPL"].extended.is_none());
    assert!(quotes["BRK.B"].broker_levels.is_none());
    assert_eq!(quotes["AAPL"].previous_day_price, Some(198.0));
    assert_eq!(quotes["AAPL"].timestamp_ms, Some(OPEN));
    assert!(!quotes["AAPL"].trade_time_unknown);
    assert!(!quotes["AAPL"].delayed);
    assert!(!quotes["AAPL"].previous_close_only);
    assert!(!quotes["AAPL"].market_closed);
    assert!(quotes["BRK.B"].market_closed);
    assert!(!quotes["BRK.B"].delayed);
    assert_eq!(quotes["BRK.B"].timestamp_ms, Some(OPEN));
}

#[test]
fn a_share_waiting_for_a_line_is_told_from_one_without_a_price() {
    let rig = Rig::new();
    rig.gateway.answer_priced(Priced {
        waiting: vec!["BRK B".to_owned()],
        ..Priced::default()
    });
    let requests = ["BRK.B", "NOPE"].map(|text| QuoteRequest::plain(DataSource::Ibkr, text));
    let fetched = venue(&rig).fetch_quotes(Market::Spot, &requests).unwrap();
    assert_eq!(
        fetched.outcome.waiting.into_iter().collect::<Vec<_>>(),
        ["BRK.B"]
    );
    assert!(fetched.outcome.failed.is_empty(), "no backoff for the rest");
}

#[test]
fn only_us_stock_trades_from_the_current_realtime_session_get_an_extended_price() {
    use local_charts_market_core::market::quote::ExtendedSession;
    let rig = Rig::new();
    let pre = OPEN - 30 * MINUTE;
    let stock = Price {
        ticker: "AAPL".to_owned(),
        last: 201.5,
        bid: Some(201.4),
        ask: None,
        previous_close: Some(200.0),
        trade_at_ms: Some(pre),
        received_at_ms: pre + 400,
        closed: true,
        data_kind: MarketDataKind::Realtime,
        basis: PriceBasis::Trade,
    };
    let foreign = "000660@KRX.KRW.135790";
    rig.gateway.answer_prices(vec![
        stock.clone(),
        Price {
            ticker: foreign.to_owned(),
            ..stock.clone()
        },
        Price {
            ticker: "MSFT".to_owned(),
            trade_at_ms: None,
            ..stock.clone()
        },
        Price {
            ticker: "SPY".to_owned(),
            data_kind: MarketDataKind::Delayed,
            ..stock.clone()
        },
        Price {
            ticker: "AMD".to_owned(),
            basis: PriceBasis::PreviousClose,
            ..stock
        },
    ]);
    let requests = ["AAPL", foreign, "MSFT", "SPY", "AMD"]
        .map(|text| QuoteRequest::plain(DataSource::Ibkr, text));
    let quotes = venue(&rig)
        .fetch_quotes(Market::Spot, &requests)
        .unwrap()
        .outcome
        .quotes;
    assert_eq!(
        rig.gateway.asked().len(),
        1,
        "levels reuse the existing round"
    );
    let ext = quotes["AAPL"].extended.unwrap();
    assert_eq!(ext.session, ExtendedSession::Pre);
    assert_eq!(
        (ext.price, ext.timestamp_ms, ext.regular_close),
        (201.5, pre, 200.0)
    );
    assert_eq!(quotes["AAPL"].broker_levels.as_ref().unwrap().ask, None);
    assert!(quotes[foreign].broker_levels.is_none());
    for key in [foreign, "MSFT", "SPY", "AMD"] {
        assert!(quotes[key].extended.is_none(), "{key}");
    }
    let spy = quotes["SPY"].broker_levels.as_ref().unwrap();
    assert_eq!(spy.delivery.kind, MarketDataKind::Delayed);
    let amd = &quotes["AMD"];
    assert_eq!(
        amd.broker_levels.as_ref().unwrap().previous_close,
        Some(201.5)
    );
    assert!(amd.timestamp_ms.is_none() && amd.previous_day_price.is_none());
}

#[test]
fn only_open_realtime_midpoints_are_timed_by_the_sides_arrival() {
    let rig = Rig::new();
    let ticker = "EUR.USD@IDEALPRO.USD.CASH.1";
    let requests = [QuoteRequest::plain(DataSource::Ibkr, ticker)];
    for (closed, kind, received, expected) in [
        (false, MarketDataKind::Realtime, OPEN, Some(OPEN)),
        (true, MarketDataKind::Realtime, OPEN, None),
        (false, MarketDataKind::Realtime, 0, None),
        (false, MarketDataKind::Unknown, OPEN, None),
        (false, MarketDataKind::Frozen, OPEN, None),
        (false, MarketDataKind::Delayed, OPEN, None),
    ] {
        rig.gateway.answer_prices(vec![Price {
            ticker: ticker.into(),
            last: 1.2,
            bid: Some(1.19),
            ask: Some(1.21),
            previous_close: Some(1.18),
            trade_at_ms: Some(OPEN - 1_000),
            received_at_ms: received,
            closed,
            data_kind: kind,
            basis: PriceBasis::Midpoint,
        }]);
        let fetched = venue(&rig).fetch_quotes(Market::Spot, &requests).unwrap();
        let quote = &fetched.outcome.quotes[ticker];
        assert_eq!(quote.timestamp_ms, expected, "{closed} {kind:?} {received}");
        assert_eq!(quote.trade_time_unknown, expected.is_none());
        assert_eq!(quote.previous_day_price, Some(1.18));
        assert!(!quote.previous_close_only);
    }
}

#[test]
fn delayed_frozen_untimed_and_close_only_quotes_propagate_honestly() {
    let rig = Rig::new();
    rig.gateway.answer_prices(vec![
        Price {
            ticker: "AAPL".to_owned(),
            last: 201.0,
            bid: None,
            ask: None,
            previous_close: Some(199.0),
            trade_at_ms: Some(OPEN - 900_000),
            received_at_ms: OPEN,
            closed: false,
            data_kind: MarketDataKind::Delayed,
            basis: PriceBasis::Trade,
        },
        Price {
            ticker: "MSFT".to_owned(),
            last: 410.0,
            bid: None,
            ask: None,
            previous_close: Some(408.0),
            trade_at_ms: None,
            received_at_ms: OPEN,
            closed: false,
            data_kind: MarketDataKind::Realtime,
            basis: PriceBasis::Trade,
        },
        Price {
            ticker: "SPY".to_owned(),
            last: 555.0,
            bid: None,
            ask: None,
            previous_close: Some(554.0),
            trade_at_ms: Some(OPEN),
            received_at_ms: OPEN,
            closed: false,
            data_kind: MarketDataKind::DelayedFrozen,
            basis: PriceBasis::PreviousClose,
        },
        Price {
            ticker: "NVDA".to_owned(),
            last: 130.0,
            bid: None,
            ask: None,
            previous_close: Some(128.0),
            trade_at_ms: None,
            received_at_ms: OPEN,
            closed: true,
            data_kind: MarketDataKind::DelayedFrozen,
            basis: PriceBasis::Trade,
        },
    ]);
    let requests =
        ["AAPL", "MSFT", "SPY", "NVDA"].map(|text| QuoteRequest::plain(DataSource::Ibkr, text));
    let quotes = venue(&rig)
        .fetch_quotes(Market::Spot, &requests)
        .unwrap()
        .outcome
        .quotes;

    // Delayed trade keeps its trade timestamp and marks `delayed`.
    let aapl = &quotes["AAPL"];
    assert!(aapl.delayed);
    assert!(!aapl.previous_close_only);
    assert!(!aapl.trade_time_unknown);
    assert_eq!(aapl.timestamp_ms, Some(OPEN - 900_000));
    assert_eq!(aapl.previous_day_price, Some(199.0));

    // Real-time trade with no trade timestamp leaves `timestamp_ms: None` and `trade_time_unknown`.
    let msft = &quotes["MSFT"];
    assert!(!msft.delayed);
    assert!(!msft.previous_close_only);
    assert!(msft.trade_time_unknown);
    assert_eq!(msft.timestamp_ms, None);

    // Close-only quote clears `previous_day_price` and `timestamp_ms`, and marks `previous_close_only`.
    let spy = &quotes["SPY"];
    assert!(spy.delayed);
    assert!(spy.previous_close_only);
    assert!(spy.trade_time_unknown);
    assert_eq!(spy.previous_day_price, None);
    assert_eq!(spy.timestamp_ms, None);

    // DelayedFrozen while closed propagates both `delayed` and `market_closed`.
    let nvda = &quotes["NVDA"];
    assert!(nvda.delayed);
    assert!(nvda.market_closed);
    assert!(nvda.trade_time_unknown);
    assert_eq!(nvda.timestamp_ms, None);
}

#[test]
fn a_program_that_is_not_running_fails_the_round_for_the_venue() {
    let rig = Rig::new();
    rig.gateway
        .fail_prices(Error::NotRunning("127.0.0.1:7497".to_owned()));
    let error = venue(&rig)
        .fetch_quotes(
            Market::Spot,
            &[QuoteRequest::plain(DataSource::Ibkr, "AAPL")],
        )
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::NotListening);
}

#[test]
fn a_chain_lists_every_strike_and_marks_those_near_the_price() {
    let rig = Rig::new();
    // Twenty-five strikes, calls and puts: more than are marked.
    let contracts: Vec<String> = (0..25)
        .flat_map(|step| {
            ["C", "P"].map(|right| format!("AAPL261218{right}{:08}", (100 + step * 10) * 1000))
        })
        .collect();
    let listed: Vec<&str> = contracts.iter().map(String::as_str).collect();
    let mark = |symbol: &str| OptionMark {
        symbol: symbol.to_owned(),
        bid: Some(1.0),
        ask: Some(1.2),
        ..OptionMark::default()
    };
    rig.gateway
        .list_options(
            // The first ended the day before.
            vec![20_769, 20_805, 20_833],
            &listed,
            listed.iter().map(|s| mark(s)).collect(),
        )
        .answer_prices(vec![Price {
            ticker: "AAPL".to_owned(),
            last: 220.5,
            bid: None,
            ask: None,
            previous_close: None,
            trade_at_ms: Some(OPEN),
            received_at_ms: OPEN,
            closed: false,
            data_kind: MarketDataKind::Realtime,
            basis: PriceBasis::Trade,
        }]);

    let chain = venue(&rig).fetch_option_chain("aapl", None).expect("chain");

    assert_eq!(chain.expiry, Some(20_805), "the soonest date");
    assert_eq!(chain.expiries, [20_805, 20_833]);
    assert_eq!(chain.underlying_price, Some(220.5));
    assert_eq!((chain.calls.len(), chain.puts.len()), (25, 25));
    assert!(
        chain
            .calls
            .windows(2)
            .all(|two| two[0].strike < two[1].strike)
    );
    let marked: Vec<f64> = chain
        .calls
        .iter()
        .filter(|quote| quote.bid.is_some())
        .map(|quote| quote.strike)
        .collect();
    assert_eq!(marked.len(), 20);
    assert_eq!((marked[0], marked[19]), (130.0, 320.0));
    let at = |strike: f64| move |quote: &&OptionQuote| quote.strike == strike;
    assert!(chain.calls.iter().find(at(200.0)).unwrap().in_the_money);
    assert!(!chain.puts.iter().find(at(200.0)).unwrap().in_the_money);
}

#[test]
fn a_whole_contract_symbol_is_found_without_a_symbol_search() {
    let rig = Rig::new();
    let found = venue(&rig)
        .search_tickers("aapl261218c00200000")
        .expect("search");
    let hit = &found.hits[0];
    assert_eq!(hit.full_symbol, "AAPL261218C00200000");
    assert!(rig.gateway.asked().is_empty());
}

/// An option's symbol drops the space of `BRK B`, so the chain of a charted contract asks for
/// `BRKB`.
#[test]
fn the_chain_of_a_class_share_is_found_from_its_option_root() {
    let rig = Rig::default();
    rig.gateway
        .list_options(vec![20_805], &["BRKB270115C00470000"], Vec::new())
        .list_options_only_for("BRK B");

    let chain = venue(&rig).fetch_option_chain("BRKB", None).expect("chain");

    assert_eq!(chain.underlying, "BRK.B");
    assert_eq!(chain.calls.len(), 1);
}

#[test]
fn a_regular_korean_session_survives_when_new_york_is_closed() {
    let rig = Rig::new();
    let id = "000660@KRX.KRW.135790";
    // Wednesday 16 December 2026 00:00 UTC is 09:00 in Seoul.
    let first = 20_803 * 86_400_000;
    rig.gateway.answer_bars(minute_bars(first, 1, 3));
    let rows = venue(&rig)
        .fetch_candles(&CandleRequest::latest(&symbol(id), Timeframe::MINUTE_1, 3))
        .unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].open_time, first);
    assert!(
        matches!(&rig.gateway.asked()[0],GatewayAsked::Bars{feed:BarFeed::Regular,ticker,..} if ticker==id)
    );

    // TWS gives a local calendar date. The corresponding Seoul midnight is
    // the previous UTC afternoon, including on the first day of a week.
    let grid = DataSource::Ibkr.market_grid(id);
    for (length, day) in [(Timeframe::DAY_1, FRIDAY), (Timeframe::WEEK_1, FRIDAY - 4)] {
        let rig = Rig::new();
        rig.gateway.answer_bars(vec![bar(Stamp::Day(FRIDAY), 10.0)]);
        let rows = venue(&rig)
            .fetch_candles(&CandleRequest::latest(&symbol(id), length, 1))
            .expect("Korean daily history");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].open_time, day * DAY_MS - 9 * 3_600_000);
        assert_eq!(grid.trading_day(rows[0].open_time), day);
    }
}

fn day_bars(last: i64, count: i64) -> Vec<Bar> {
    (last + 1 - count..=last)
        .map(|day| bar(Stamp::Day(day), 100.0))
        .collect()
}

fn counts(rig: &Rig) -> Vec<usize> {
    rig.gateway
        .asked()
        .iter()
        .map(|asked| match asked {
            GatewayAsked::Bars { count, .. } => *count,
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn years_of_days_are_one_request_and_steps_after_one_that_never_answers() {
    let market = symbol("AAPL");
    let request = CandleRequest::between(&market, Timeframe::DAY_1, 0, FRIDAY * DAY_MS, 3_000);
    let rig = Rig::new();
    rig.gateway.answer_bars(day_bars(FRIDAY - 1, 3_000));
    assert_eq!(venue(&rig).fetch_candles(&request).unwrap().len(), 3_000);
    assert_eq!(counts(&rig), [3_000]);

    let rig = Rig::new();
    let ibkr = venue(&rig);
    let steps = |rig: &Rig| {
        rig.gateway
            .answer_bars(day_bars(FRIDAY - 1, 2_000))
            .answer_bars(day_bars(FRIDAY - 2_001, 1_000));
    };
    rig.gateway.fail_bars(Error::TimedOut);
    steps(&rig);
    assert_eq!(ibkr.fetch_candles(&request).unwrap().len(), 3_000);
    assert_eq!(counts(&rig), [3_000, 2_000, 1_000]);
    // It is not tried again each time.
    steps(&rig);
    assert_eq!(ibkr.fetch_candles(&request).unwrap().len(), 3_000);
    assert_eq!(counts(&rig)[3..], [2_000, 1_000]);
}

#[test]
fn one_failed_page_costs_at_most_one_more_request() {
    let refused = |code, message: &str| Error::Refused {
        code,
        message: message.to_owned(),
    };
    let asked = |session, first: Error, second: Option<Error>| {
        let rig = Rig::new();
        rig.gateway.fail_bars(first);
        // Never read, unless another request is made.
        for _ in 0..4 {
            match &second {
                Some(error) => rig.gateway.fail_bars(error.clone()),
                None => rig.gateway.answer_bars(Vec::new()),
            };
        }
        let market = symbol("AAPL").in_session(session);
        let page = CandleRequest::between(&market, Timeframe::MINUTE_5, 0, OPEN, 5_000);
        let _ = venue(&rig).fetch_candles(&page);
        counts(&rig)
    };
    let regular = SessionMode::Regular;
    let too_long = || {
        refused(
            162,
            "Historical Market Data Service error message:Time length exceed max.",
        )
    };
    for error in [
        refused(
            162,
            "Trading TWS session is connected from a different IP address",
        ),
        refused(
            322,
            "Only 50 simultaneous API historical data requests can be made",
        ),
        Error::Malformed("1970".into()),
        Error::NotRunning(String::new()),
        Error::Disconnected,
    ] {
        assert_eq!(asked(regular, error.clone(), None), [4_000], "{error:?}");
    }
    // What a shorter page can help.
    for error in [Error::TimedOut, too_long()] {
        assert_eq!(asked(regular, error.clone(), None), [4_000, 2_000]);
        assert_eq!(asked(regular, error, Some(Error::TimedOut)), [4_000, 2_000]);
    }
}

/// Bars of `minutes` that end right before `OPEN`, in pages of `sizes`, newest page first.
fn pages_back(rig: &Rig, minutes: i64, sizes: &[usize]) {
    let mut end = OPEN;
    for size in sizes {
        end -= *size as i64 * minutes * MINUTE;
        rig.gateway.answer_bars(minute_bars(end, minutes, *size));
    }
}

#[test]
fn a_long_page_that_comes_back_short_is_not_the_start_until_nothing_is_older() {
    let read = |id: &str, count, sizes: &[usize], then: &[usize]| {
        let rig = Rig::new();
        pages_back(&rig, 5, sizes);
        if !then.is_empty() {
            rig.gateway.fail_bars(Error::TimedOut);
            pages_back(&rig, 5, then);
        }
        rig.gateway.answer_bars(Vec::new());
        let market = symbol(id);
        let request = CandleRequest::between(&market, Timeframe::MINUTE_5, 0, OPEN, count);
        let rows = venue(&rig).fetch_candles(&request).unwrap();
        assert!(
            rows.windows(2)
                .all(|two| two[0].open_time < two[1].open_time)
        );
        (rows.len(), counts(&rig))
    };
    // A share with quiet minutes, listed inside the step that follows.
    let thin = "000660@KRX.KRW.101";
    assert_eq!(
        read(thin, 5_000, &[3_100, 700], &[]),
        (3_800, vec![4_000, 2_000])
    );
    // A liquid one costs nothing more.
    assert_eq!(read(thin, 4_000, &[4_000], &[]), (4_000, vec![4_000]));
    // Nothing older is ever answered: short pages find the start as they did before.
    assert_eq!(
        read(thin, 4_000, &[3_800], &[2_000, 1_800]),
        (3_800, vec![4_000, 2_000, 2_000, 2_000])
    );
}

#[test]
fn corn_which_trades_less_than_its_page_is_counted_by_is_read_all_the_way() {
    let rig = Rig::new();
    let sizes = [3_587, 2_000, 3_587, 2_000];
    pages_back(&rig, 5, &sizes);
    let market = symbol("ZCH7@CBOT.USD.FUT.101");
    let request = CandleRequest::between(&market, Timeframe::MINUTE_5, 0, OPEN, 11_000);
    let rows = venue(&rig).fetch_candles(&request).unwrap();
    assert_eq!(counts(&rig), [4_000, 2_000, 4_000, 2_000]);
    // The bars here also fill the hours it is shut, which the chart leaves out.
    let mut end = OPEN;
    for size in sizes {
        let start = end - size as i64 * 5 * MINUTE;
        let held = rows
            .iter()
            .filter(|row| (start..end).contains(&row.open_time));
        assert!(held.count() > size / 2);
        end = start;
    }
}

#[test]
fn a_later_page_that_is_not_answered_makes_the_next_attempts_short() {
    let rig = Rig::new();
    let ibkr = venue(&rig);
    let half_hours = Timeframe::MINUTE_30;
    let market = symbol("000660@KRX.KRW.101");
    pages_back(&rig, 30, &[4_000]);
    rig.gateway.fail_bars(Error::TimedOut);
    let page = CandleRequest::between(&market, half_hours, 0, OPEN, 5_000);
    assert!(ibkr.fetch_candles(&page).is_err());
    assert_eq!(counts(&rig), [4_000, 1_000]);
    assert!(ibkr.answers_short_pages(&market, half_hours));
    // One short page that does not answer changes nothing by itself.
    let rig = Rig::new();
    let ibkr = venue(&rig);
    rig.gateway.fail_bars(Error::TimedOut);
    let page = CandleRequest::between(&market, half_hours, 0, OPEN, 1_000);
    assert!(ibkr.fetch_candles(&page).is_err());
    assert!(!ibkr.answers_short_pages(&market, half_hours));
}

#[test]
fn a_session_shorter_than_new_yorks_is_read_in_pages_a_year_of_it_fills() {
    let rig = Rig::new();
    pages_back(&rig, 30, &[2_000, 2_000, 1_000]);
    let market = symbol("2330@TWSE.TWD.101");
    let page = CandleRequest::between(&market, Timeframe::MINUTE_30, 0, OPEN, 5_000);
    assert_eq!(venue(&rig).fetch_candles(&page).unwrap().len(), 5_000);
    assert_eq!(counts(&rig), [2_000, 2_000, 1_000]);
}

#[test]
fn a_night_that_does_not_answer_has_no_shorter_day_read_in_its_place() {
    let rig = Rig::new();
    rig.gateway
        .answer_bars(minute_bars(OPEN - 60 * MINUTE, 5, 10))
        .fail_bars(Error::TimedOut)
        .answer_bars(Vec::new())
        .answer_bars(Vec::new());
    let market = symbol("AAPL").in_session(SessionMode::Hours24);
    let page = CandleRequest::between(&market, Timeframe::MINUTE_5, 0, OPEN, 5_000);
    let error = venue(&rig).fetch_candles(&page).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Interrupted);
    assert_eq!(counts(&rig), [5_000, 5_000]);
}

#[test]
fn a_pacing_refusal_is_not_answered_with_another_request() {
    let rig = Rig::new();
    rig.gateway.fail_bars(Error::Refused {
        code: 162,
        message: "Historical data request pacing violation".into(),
    });
    let market = symbol("AAPL");
    let error = venue(&rig)
        .fetch_candles(&CandleRequest::between(
            &market,
            Timeframe::DAY_1,
            0,
            FRIDAY * DAY_MS,
            3_000,
        ))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::RateLimited);
    assert_eq!(counts(&rig), [3_000]);
}
