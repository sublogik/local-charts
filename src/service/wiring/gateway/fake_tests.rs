//! The real client (`TwsGateway`, on `ibapi`) against the fake Trader Workstation, over a loopback
//! socket: the wire, the connection, pacing, the kept live bars, and how the program's refusals
//! come back. Nothing here says what Interactive Brokers really answers; see `fake_tws.rs`.

use super::bars::Patience;
use super::fake_tws::{CLIENT_ID_IN_USE, FakeTws, NO_SECURITY_DEFINITION, PACING_VIOLATION};
use super::{Connection, TwsGateway};
use local_charts_market::ports::gateway::{
    Bar, BarFeed, BarsRequest, Error, Gateway, MarketDataKind, PriceBasis, Stamp,
};
use local_charts_market_core::Timeframe;
use local_charts_market_core::market::option::{self, Right};
use std::time::{Duration, Instant};

/// Wednesday 2026-12-16 10:31:30 in New York: an hour into a session, no holiday near.
const MIDSESSION: i64 = 1_797_435_090;
/// The same day, 16:30: the session is over.
const AFTER_CLOSE: i64 = 1_797_456_600;
/// 2026-12-16 as days since 1970.
const DAY: i64 = 20_803;

fn rig() -> (FakeTws, TwsGateway) {
    let fake = FakeTws::start("127.0.0.1:0").expect("a free port");
    fake.set_now(MIDSESSION);
    let gateway = TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(fake.port()),
        reserved_lines: 0,
    });
    (fake, gateway)
}

fn newest(ticker: &str, length: Timeframe, count: usize) -> BarsRequest<'_> {
    BarsRequest {
        feed: BarFeed::Regular,
        ticker,
        length,
        before_ms: None,
        count,
    }
}

fn start_ms(bar: &Bar) -> i64 {
    match bar.stamp {
        Stamp::Instant(ms) => ms,
        Stamp::Day(day) => day * 86_400_000,
    }
}

fn assert_ascending(bars: &[Bar]) {
    for pair in bars.windows(2) {
        assert!(
            start_ms(&pair[0]) < start_ms(&pair[1]),
            "{:?} before {:?}",
            pair[0].stamp,
            pair[1].stamp
        );
    }
}

#[test]
fn it_connects_with_the_first_free_client_id_and_says_when_nothing_listens() {
    let (fake, gateway) = rig();
    fake.options().held_ids.extend([4300, 4301]);
    gateway.check().expect("connects past the held ids");
    assert_eq!(fake.client_ids(), [4302]);
    assert_eq!(
        fake.wait_for("market-data-type", 1)
            .iter()
            .map(|request| request.detail.as_str())
            .collect::<Vec<_>>(),
        ["4"],
        "real-time where the account has it, delayed where not"
    );

    let port = fake.port();
    drop(fake);
    let gateway = TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(port),
        reserved_lines: 0,
    });
    match gateway.check() {
        Err(Error::NotRunning(address)) => assert!(address.contains(&port.to_string())),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_client_id_held_is_not_running_with_the_address() {
    let (fake, gateway) = rig();
    fake.options().held_ids.extend(4300..4310);
    assert!(matches!(gateway.check(), Err(Error::NotRunning(_))));
    // The code of the refusal is the protocol's, so a changed id would be noticed here.
    assert_eq!(CLIENT_ID_IN_USE, 326);
}

#[test]
fn a_search_keeps_multiple_venues_with_their_names_and_kinds() {
    let (fake, gateway) = rig();
    let found = gateway.search("AAPL").expect("search");
    let tickers: Vec<_> = found
        .iter()
        .map(|share| (share.ticker.as_str(), share.exchange.as_str()))
        .collect();
    // The warrant is a different security type. Both stock listings remain selectable.
    assert_eq!(
        tickers,
        [("AAPL", "NASDAQ"), ("AAPL", "MEXI"), ("AAPLX", "PINK")]
    );
    assert_eq!(found[1].currency, "MXN");
    assert_eq!(found[1].con_id, 38_709_041);
    assert_eq!(found[0].name, "APPLE INC");
    assert!(!found[0].fund);

    // A partial directory hit must not suppress a later server search.
    let (prefix, complete) = gateway.cached_search("aa").expect("suggestions");
    assert!(!complete);
    assert_eq!(prefix, found);
    let apple = found;
    let found = gateway.search("SPY").expect("search");
    assert_eq!(gateway.search("aapl").unwrap(), apple);
    assert_eq!(gateway.cached_search("aapl"), Some((apple, true)));
    assert_eq!(fake.requests_of("search").len(), 2);
    assert_eq!(gateway.activity().quotes, 0);
    assert_eq!(found.len(), 1);
    assert!(found[0].fund, "stockType ETF");
    // Names are asked for once per share.
    let asked = fake.requests_of("contract").len();
    gateway.search("SPY").expect("search");
    assert_eq!(fake.requests_of("contract").len(), asked);
    // A stock ticker can resemble a dated future. Preserve the confirmed
    // stock without asking for speculative derivative details.
    let before = fake.requests_of("contract").len();
    let stock = gateway.search("ZQXH7").expect("alphanumeric stock");
    assert_eq!(stock.len(), 1);
    assert_eq!(stock[0].con_id, 986_456);
    assert_eq!(fake.requests_of("contract").len(), before + 1);
    assert!(gateway.search("ZZZUNKNOWN").unwrap().is_empty());
    // The share class comes back as the program writes it.
    let found = gateway.search("BRK").expect("search");
    assert_eq!(found[0].ticker, "BRK B");
}

#[test]
fn broker_can_qualify_a_future_outside_both_the_shortcuts_and_the_stock_index() {
    use local_charts_market_core::market::ibkr_listing::Kind;
    let (fake, gateway) = rig();
    let first = gateway.search("QQS").expect("unknown but qualified");
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].kind, Kind::ContinuousFuture);
    assert_eq!(first[1].kind, Kind::Future);
    assert_eq!((&*first[1].exchange, &*first[1].currency), ("EUREX", "EUR"));
    assert_eq!(gateway.search("/QQS").unwrap(), first);
    assert_eq!(gateway.search("QQSH7").unwrap(), [first[1].clone()]);
    assert_eq!(fake.requests_of("search").len(), 1);
    assert_eq!(fake.requests_of("contract").len(), 2);
    assert_eq!(gateway.activity().quotes, 0);
}

#[test]
fn multi_asset_search_bars_and_quotes_work_across_futures_indices_forex_and_crypto() {
    use local_charts_market_core::market::ibkr_listing::{Kind as AssetKind, Listing};
    let (fake, gateway) = rig();

    // One FUT and one CONTFUT request. A dated search reuses the same list
    // without subscribing to either product or silently picking a different date.
    let found = gateway.search("/MES").expect("search /MES");
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].kind, AssetKind::ContinuousFuture);
    assert_eq!(found[0].ticker, "MES");
    let mes = found
        .iter()
        .find(|s| s.kind == AssetKind::Future && s.ticker == "MESM6")
        .expect("dated MES future");
    assert_eq!(mes.con_id, found[0].con_id);
    assert_eq!(gateway.search("/MESM6").unwrap(), [mes.clone()]);
    assert!(gateway.search("MESH7").unwrap().is_empty());
    assert_eq!(gateway.activity().searches, 2);
    assert_eq!(gateway.activity().quotes, 0);
    assert_eq!(mes.exchange, "CME");
    assert_eq!(mes.currency, "USD");
    let mes_id = Listing::id_for(
        mes.kind,
        &mes.ticker,
        &mes.exchange,
        &mes.currency,
        mes.con_id,
    )
    .unwrap();

    // Index search returns SPX on CBOE.
    let found = gateway.search("SPX").expect("search SPX");
    let spx = found
        .iter()
        .find(|s| s.kind == AssetKind::Index && s.ticker == "SPX")
        .expect("SPX index");
    assert_eq!(spx.exchange, "CBOE");
    let spx_id = Listing::id_for(
        spx.kind,
        &spx.ticker,
        &spx.exchange,
        &spx.currency,
        spx.con_id,
    )
    .unwrap();

    // Forex search returns EUR.USD on IDEALPRO.
    let found = gateway.search("EURUSD").expect("search EURUSD");
    let eur = found
        .iter()
        .find(|s| s.kind == AssetKind::Forex && s.ticker == "EUR.USD")
        .expect("EUR.USD forex");
    assert_eq!(eur.exchange, "IDEALPRO");
    let eur_id = Listing::id_for(
        eur.kind,
        &eur.ticker,
        &eur.exchange,
        &eur.currency,
        eur.con_id,
    )
    .unwrap();

    // Crypto search returns BTC on PAXOS.
    let found = gateway.search("BTC").expect("search BTC");
    let btc = found
        .iter()
        .find(|s| s.kind == AssetKind::Crypto && s.ticker == "BTC")
        .expect("BTC crypto");
    assert_eq!(btc.exchange, "PAXOS");
    let btc_id = Listing::id_for(
        btc.kind,
        &btc.ticker,
        &btc.exchange,
        &btc.currency,
        btc.con_id,
    )
    .unwrap();

    // Historical & live bars use each asset's real exchange, RTH flag, and WhatToShow.
    gateway
        .bars(&newest(&mes_id, Timeframe::MINUTE_5, 10))
        .expect("MES bars");
    gateway
        .bars(&newest(&spx_id, Timeframe::MINUTE_5, 10))
        .expect("SPX bars");
    gateway
        .bars(&newest(&eur_id, Timeframe::MINUTE_5, 10))
        .expect("EUR.USD bars");
    gateway
        .bars(&newest(&btc_id, Timeframe::MINUTE_5, 10))
        .expect("BTC bars");
    let sent = fake.requests_of("historical");
    assert_eq!(sent.len(), 4);
    assert!(
        sent[0].detail.contains("what=TRADES via=CME rth=false"),
        "{}",
        sent[0].detail
    );
    assert!(
        sent[1].detail.contains("what=TRADES via=CBOE rth=true"),
        "{}",
        sent[1].detail
    );
    assert!(
        sent[2]
            .detail
            .contains("what=MIDPOINT via=IDEALPRO rth=false"),
        "{}",
        sent[2].detail
    );
    assert!(
        sent[3].detail.contains("what=TRADES via=PAXOS rth=false"),
        "{}",
        sent[3].detail
    );

    // Watchlist quotes resolve midpoint for EUR.USD from Bid/Ask and trade prices for MES/SPX.
    let quotes = gateway
        .prices(&[mes_id.as_str(), spx_id.as_str(), eur_id.as_str()])
        .expect("multi-asset prices");
    assert_eq!(quotes.len(), 3);
    let eur_quote = quotes.iter().find(|p| p.ticker == eur_id).unwrap();
    assert_eq!(eur_quote.basis, PriceBasis::Midpoint);
    assert!(eur_quote.last > 0.5 && eur_quote.last < 2.0);
}

#[test]
fn adjusted_daily_history_and_trades_cannot_share_a_page_or_open_an_adjusted_stream() {
    let (fake, mut gateway) = rig();
    gateway.patience.now_ms = || MIDSESSION * 1000;
    let adjusted = BarsRequest {
        feed: BarFeed::AdjustedLast,
        ..newest("AAPL", Timeframe::DAY_1, 40)
    };
    let bars = gateway.bars(&adjusted).unwrap();
    assert_eq!(bars.len(), 40);
    let earlier = gateway
        .bars(&BarsRequest {
            before_ms: Some(start_ms(&bars[30])),
            count: 4,
            ..adjusted
        })
        .unwrap();
    assert_eq!(earlier, bars[26..30]);
    assert_eq!(gateway.bars(&adjusted).unwrap(), bars);
    let history = fake.requests_of("historical");
    assert_eq!(history.len(), 1);
    assert!(
        history[0]
            .detail
            .contains("end=\"\" keep=false what=ADJUSTED_LAST via=SMART rth=true"),
        "{}",
        history[0].detail
    );
    gateway
        .bars(&BarsRequest {
            feed: BarFeed::Regular,
            before_ms: Some(MIDSESSION * 1000),
            ..adjusted
        })
        .unwrap();
    let history = fake.requests_of("historical");
    assert_eq!(history.len(), 2);
    assert!(
        history[1]
            .detail
            .contains("keep=false what=TRADES via=SMART rth=true")
    );
    assert_eq!(gateway.activity().active_live, 0);
    assert_eq!(gateway.activity().quotes, 0);
}

#[test]
fn continuous_roots_share_blank_ended_history_and_never_open_live_lines() {
    let (fake, mut gateway) = rig();
    gateway.patience.now_ms = || MIDSESSION * 1000;
    let root = "MES@CME.USD.CONTFUT.711280073";
    let request = BarsRequest {
        feed: BarFeed::Extended,
        ..newest(root, Timeframe::MINUTE_5, 40)
    };
    let contract = super::bars::contract(root);
    assert_eq!(
        contract.security_type,
        Some(ibapi::contracts::SecurityType::ContinuousFuture)
    );
    assert_eq!(contract.contract_id, 0);
    let bars = gateway.bars(&request).unwrap();
    assert_eq!(bars.len(), 40);
    assert_eq!(gateway.bars(&request).unwrap(), bars);
    let first = fake.requests_of("historical");
    assert_eq!(first.len(), 1);
    assert!(
        first[0]
            .detail
            .contains("end=\"\" keep=false what=TRADES via=CME rth=false"),
        "{}",
        first[0].detail
    );
    assert!(gateway.prices(&[root]).unwrap().is_empty());
    assert_eq!(gateway.activity().active_live, 0);
    assert_eq!(gateway.activity().quotes, 0);
    let end = start_ms(&bars[15]) + 90_000;
    let older = gateway
        .bars(&BarsRequest {
            before_ms: Some(end),
            count: 8,
            ..request
        })
        .unwrap();
    assert_eq!(older.len(), 8);
    assert_eq!(
        older.last(),
        Some(&bars[14]),
        "cannot read the rest of a replay candle"
    );
    let daily = BarsRequest {
        length: Timeframe::DAY_1,
        ..request
    };
    let days = gateway.bars(&daily).unwrap();
    assert_eq!(days.len(), 40);
    // Even a boundary just before now cannot show the close of a forming candle.
    let earlier = gateway
        .bars(&BarsRequest {
            before_ms: Some(MIDSESSION * 1000 - 1),
            count: 2,
            ..request
        })
        .unwrap();
    assert_eq!(earlier.last(), Some(&bars[38]));
    assert_eq!(gateway.bars(&request).unwrap(), bars);
    let history = fake.requests_of("historical");
    assert_eq!(history.len(), 2, "one shared snapshot per interval");
    assert!(
        history
            .iter()
            .all(|r| r.detail.contains("end=\"\" keep=false"))
    );
}

#[test]
fn dated_futures_share_one_daily_page_across_the_three_desk_timeframes() {
    let (fake, mut gateway) = rig();
    gateway.patience.now_ms = || MIDSESSION * 1000;
    let request = BarsRequest {
        before_ms: Some(MIDSESSION * 1000 + 1),
        feed: BarFeed::Extended,
        ..newest("MESM6@CME.USD.FUT.711280073", Timeframe::DAY_1, 2000)
    };
    let first = gateway.bars(&request).expect("initial daily coverage");
    assert!(!first.is_empty());
    std::thread::scope(|s| {
        for count in [2000, 1200, 250, 20, 800, 2000, 200, 2000] {
            let g = &gateway;
            s.spawn(move || {
                let data = g.bars(&BarsRequest { count, ..request }).unwrap();
                assert!(!data.is_empty() && data.len() <= count);
            });
        }
    });
    let sent = fake.requests_of("historical");
    assert_eq!(sent.len(), 1, "all subscribers reuse the one daily page");
    assert!(sent.iter().all(|r| {
        r.detail
            .contains("keep=false what=TRADES via=CME rth=false")
    }));
}

#[test]
fn a_share_and_size_keep_separate_regular_extended_and_overnight_streams() {
    let (fake, gateway) = rig();
    for _ in 0..2 {
        for feed in [BarFeed::Regular, BarFeed::Extended, BarFeed::Overnight] {
            gateway
                .bars(&BarsRequest {
                    feed,
                    ..newest("AAPL", Timeframe::MINUTE_5, 24)
                })
                .expect("stream");
        }
    }
    let sent = fake.requests_of("historical");
    assert_eq!(sent.len(), 3);
    for (request, route) in
        sent.iter()
            .zip(["SMART rth=true", "SMART rth=false", "EARLY rth=false"])
    {
        assert!(request.detail.ends_with(route), "{}", request.detail);
    }
}

#[test]
fn the_newest_bars_come_from_one_live_request_that_keeps_them_current() {
    let (fake, gateway) = rig();
    let bars = gateway
        .bars(&newest("AAPL", Timeframe::MINUTE_5, 40))
        .expect("bars");
    assert_eq!(bars.len(), 40, "the newest count, not the whole fetch");
    assert_ascending(&bars);
    let last = *bars.last().unwrap();
    // 10:30 New York, 5 minute bars from 09:30: the bar of the clock is the newest.
    let Stamp::Instant(opened) = last.stamp else {
        panic!("{last:?}")
    };
    assert_eq!(opened, (MIDSESSION - MIDSESSION % 300) * 1000);
    assert!(last.volume.is_some_and(|volume| volume > 0.0));

    // Asking again is served from the stream: no second history request.
    gateway
        .bars(&newest("AAPL", Timeframe::MINUTE_5, 40))
        .expect("bars");
    assert_eq!(fake.requests_of("historical").len(), 1);

    // The program's clock moves on and the bar it is forming follows.
    fake.set_now(MIDSESSION + 600);
    let deadline = Instant::now() + Duration::from_secs(5);
    let moved = loop {
        let bars = gateway
            .bars(&newest("AAPL", Timeframe::MINUTE_5, 40))
            .expect("bars");
        let now_bar = *bars.last().unwrap();
        if start_ms(&now_bar) > opened || Instant::now() > deadline {
            break (bars, now_bar);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        start_ms(&moved.1) >= (MIDSESSION + 600 - 300) * 1000,
        "{:?}",
        moved.1
    );
    assert_ascending(&moved.0);
    assert_eq!(
        fake.requests_of("historical").len(),
        1,
        "still the same live request"
    );
}

#[test]
fn a_bar_that_ended_while_unwatched_is_not_lost() {
    let (fake, gateway) = rig();
    let first = gateway
        .bars(&newest("MSFT", Timeframe::MINUTE_1, 10))
        .expect("bars");
    let before = *first.last().unwrap();
    // Three minutes pass: the forming bar must end up final, and the new ones present.
    fake.set_now(MIDSESSION + 180);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let bars = gateway
            .bars(&newest("MSFT", Timeframe::MINUTE_1, 10))
            .expect("bars");
        if start_ms(bars.last().unwrap()) >= start_ms(&before) + 180_000
            || Instant::now() > deadline
        {
            assert!(
                start_ms(bars.last().unwrap()) >= start_ms(&before) + 180_000,
                "no update arrived"
            );
            assert_ascending(&bars);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn older_pages_end_where_the_chart_begins_and_fold_to_the_same_numbers() {
    let (fake, gateway) = rig();
    fake.set_now(AFTER_CLOSE);
    // The sessions before the close, as 1 minute and as 5 minute bars.
    let end_ms = AFTER_CLOSE * 1000;
    let page = |length| {
        gateway
            .bars(&BarsRequest {
                feed: BarFeed::Regular,
                ticker: "AAPL",
                length,
                before_ms: Some(end_ms),
                count: 390,
            })
            .expect("older page")
    };
    let ones = page(Timeframe::MINUTE_1);
    let fives = page(Timeframe::MINUTE_5);
    assert_ascending(&ones);
    assert!(ones.iter().all(|bar| start_ms(bar) < end_ms));
    // Whatever days come back, five of the 1 minute bars make each 5 minute bar of the same time.
    let mut compared = 0;
    for five in &fives {
        let held: Vec<_> = ones
            .iter()
            .filter(|bar| (start_ms(five)..start_ms(five) + 300_000).contains(&start_ms(bar)))
            .collect();
        if held.len() != 5 {
            continue;
        }
        compared += 1;
        assert_eq!(five.open, held[0].open);
        assert_eq!(five.close, held[4].close);
        assert_eq!(
            five.volume.unwrap(),
            held.iter().map(|bar| bar.volume.unwrap()).sum::<f64>(),
            "volume in shares adds up"
        );
        assert_eq!(
            five.high,
            held.iter().map(|bar| bar.high).fold(f64::MIN, f64::max)
        );
    }
    assert!(compared > 50, "{compared}");
    // History is one plain request each (nothing kept live).
    assert!(
        fake.requests_of("historical")
            .iter()
            .all(|request| request.detail.contains("keep=false"))
    );
}

#[test]
fn days_are_dated_by_their_trading_date_and_the_forming_day_is_last() {
    let (_fake, gateway) = rig();
    let bars = gateway
        .bars(&newest("SPY", Timeframe::DAY_1, 20))
        .expect("days");
    assert!(bars.len() >= 20);
    assert_ascending(&bars);
    let last = bars.last().unwrap();
    assert_eq!(
        last.stamp,
        Stamp::Day(DAY),
        "today's, still forming at 10:30"
    );
    assert!(
        bars.iter()
            .all(|bar| matches!(bar.stamp, Stamp::Day(day) if day % 7 != 2 && day % 7 != 3)),
        "no weekend"
    );
    // The forming day holds only the trading so far: an hour of the session.
    let full = bars[bars.len() - 2];
    assert!(last.volume.unwrap() < full.volume.unwrap());
}

/// The whole way of a chart of extended days: the venue, the feed asked for, the kept request and
/// the weeks made of its days, beside the regular ones of the same share.
#[test]
fn extended_days_come_from_their_own_stream_and_page_and_never_mix_with_regular_ones() {
    use local_charts_market::ports::fakes::{FixedClock, Rig};
    use local_charts_market::venue::candles::{CandleRequest, CandleSource};
    use local_charts_market::venues::Venues;
    use local_charts_market_core::market::session::SessionMode::{ExtendedDays, Hours24};
    use local_charts_market_core::{DataSource, Kline, VenueSymbol};
    use std::sync::Arc;
    // 21:30 in New York on the Tuesday: Wednesday's whole day has begun, its session has not.
    const NIGHT: i64 = MIDSESSION - 13 * 3600 - 90;
    let (fake, mut gateway) = rig();
    gateway.patience.now_ms = || AFTER_CLOSE * 1000;
    fake.set_now(AFTER_CLOSE);
    let gateway = Arc::new(gateway);
    let mut context = Rig::new().context();
    context.clock = Arc::new(FixedClock::at(AFTER_CLOSE * 1000));
    context.gateway = gateway.clone();
    let venue = Venues::new(&context).ibkr;
    let share = VenueSymbol::new(DataSource::Ibkr, "AAPL");
    let whole = share.clone().in_session(ExtendedDays);
    let read = |market: &VenueSymbol, length, count| -> Vec<Kline> {
        venue
            .fetch_candles(&CandleRequest::latest(market, length, count))
            .expect("candles")
    };
    let regular = read(&share, Timeframe::DAY_1, 30);
    let extended = read(&whole, Timeframe::DAY_1, 30);
    // Every day of the chart, past ones included, is of the same hours and has the same date.
    assert_eq!(regular.len(), extended.len());
    for (regular, extended) in regular.iter().zip(&extended) {
        assert_eq!(regular.open_time, extended.open_time);
        assert!(extended.volume > 2.0 * regular.volume);
        assert!(extended.high >= regular.high && extended.low <= regular.low);
    }
    assert_eq!(extended.last().unwrap().open_time, DAY * 86_400_000);
    // A week is made of those days, and dated as the regular one.
    let week = read(&whole, Timeframe::WEEK_1, 2);
    let monday = (DAY - 2) * 86_400_000;
    assert_eq!(week.last().unwrap().open_time, monday);
    let days = extended.iter().filter(|day| day.open_time >= monday);
    assert_eq!(
        week.last().unwrap().volume,
        days.map(|day| day.volume).sum::<f64>()
    );
    // Hours chosen for an intraday chart do not reach the days.
    let hours = share.clone().in_session(Hours24);
    assert_eq!(read(&hours, Timeframe::DAY_1, 30), regular);
    // A page of older days is asked with the same hours.
    let page = venue
        .fetch_candles(&CandleRequest::between(
            &whole,
            Timeframe::DAY_1,
            0,
            extended[10].open_time,
            5,
        ))
        .expect("a page");
    assert_eq!(page, extended[5..10]);
    let asked = fake.requests_of("historical");
    assert!(asked.iter().all(|r| r.detail.contains("via=SMART")));
    let kept = |rth| {
        let route = format!("keep=true what=TRADES via=SMART rth={rth}");
        asked.iter().filter(|r| r.detail.ends_with(&route)).count()
    };
    assert_eq!(kept(true), 1, "{:?}", asked.last());
    assert!(kept(false) >= 1);
    assert!(asked.last().unwrap().detail.contains("keep=false"));
    assert!(asked.last().unwrap().detail.ends_with("rth=false"));

    // The kept request begins the next date in the evening before it.
    fake.set_now(NIGHT);
    let (fake, gateway) = rig();
    fake.set_now(NIGHT);
    let night = BarsRequest {
        feed: BarFeed::Extended,
        ..newest("AAPL", Timeframe::DAY_1, 5)
    };
    let first = *gateway.bars(&night).unwrap().last().unwrap();
    assert_eq!(first.stamp, Stamp::Day(DAY));
    fake.set_now(NIGHT + 600);
    crate::service::work_queue::wait_until("the forming day never moved", || {
        let bars = gateway.bars(&night).unwrap();
        let last = bars.last().unwrap();
        last.stamp == first.stamp && last.volume > first.volume
    });
    assert_eq!(fake.requests_of("historical").len(), 1);
}

#[test]
fn prices_are_the_last_trade_and_the_close_before_it() {
    let (fake, gateway) = rig();
    let prices = gateway.prices(&["AAPL", "SPY"]).expect("prices");
    assert_eq!(prices.len(), 2);
    for price in &prices {
        assert!(price.last > 0.0);
        let close = price.previous_close.expect("the close before");
        assert_ne!(close, price.last);
    }
    // Each stream is cancelled when its answer is in.
    assert_eq!(fake.requests_of("market-data").len(), 2);
    assert_eq!(fake.wait_for("cancel-market-data", 2).len(), 2);
}

#[test]
fn delayed_data_serves_prices_to_an_account_without_a_subscription() {
    let (fake, gateway) = rig();
    fake.options().delayed_only = true;
    let prices = gateway.prices(&["AAPL"]).expect("delayed prices");
    assert_eq!(prices.len(), 1);
    assert!(prices[0].last > 0.0 && prices[0].previous_close.is_some());
    assert_eq!(prices[0].data_kind, MarketDataKind::Delayed);
    assert_eq!(prices[0].basis, PriceBasis::Trade);
    assert_eq!(prices[0].trade_at_ms, Some((MIDSESSION - 900) * 1_000));
}

#[test]
fn quote_modes_distinguish_realtime_frozen_delayed_untimed_and_close_only() {
    // 1. Real-time trade with timestamp.
    let (fake, mut gateway) = rig();
    // These answers all come; on a busy computer later than a user would wait.
    gateway.patience.price = Duration::from_secs(20);
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    let live = gateway.prices(&["AAPL"]).expect("live");
    assert_eq!(live[0].data_kind, MarketDataKind::Realtime);
    assert_eq!(live[0].basis, PriceBasis::Trade);
    assert_eq!(live[0].trade_at_ms, Some(MIDSESSION * 1_000));
    assert_eq!(live[0].received_at_ms, MIDSESSION * 1_000);
    assert!(!live[0].closed);

    // 2. Frozen (wire code 2) without delayed ticks.
    fake.options().market_data_type = Some(2);
    let frozen = gateway.prices(&["AAPL"]).expect("frozen");
    assert_eq!(frozen[0].data_kind, MarketDataKind::Frozen);
    assert_eq!(frozen[0].basis, PriceBasis::Trade);

    // 3. DelayedFrozen (wire code 4).
    fake.options().delayed_only = true;
    fake.options().market_data_type = Some(4);
    let delayed_frozen = gateway.prices(&["AAPL"]).expect("delayed frozen");
    assert_eq!(delayed_frozen[0].data_kind, MarketDataKind::DelayedFrozen);
    assert_eq!(delayed_frozen[0].basis, PriceBasis::Trade);

    // 4. Delayed inferred from delayed ticks & notice 10167 even when MarketDataType frame is absent.
    fake.options().send_market_data_type = false;
    fake.options().market_data_type = None;
    let inferred = gateway.prices(&["AAPL"]).expect("inferred delayed");
    assert_eq!(inferred[0].data_kind, MarketDataKind::Delayed);

    // 5. Delayed inferred from notice 10167 alone.
    fake.options().delayed_only = false;
    fake.options().send_market_data_type = false;
    fake.options().send_delayed_notice = true;
    let by_notice = gateway.prices(&["AAPL"]).expect("delayed by notice");
    assert_eq!(by_notice[0].data_kind, MarketDataKind::Delayed);

    // 6. Real-time trade without LastTimestamp leaves trade_at_ms = None.
    let (fake, mut gateway) = rig();
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    fake.options().send_last_timestamp = false;
    let untimed = gateway.prices(&["AAPL"]).expect("untimed");
    assert_eq!(untimed[0].data_kind, MarketDataKind::Realtime);
    assert_eq!(untimed[0].basis, PriceBasis::Trade);
    assert_eq!(untimed[0].trade_at_ms, None);

    // 7. Close-only quote (no Last/DelayedLast) during an open session is PreviousClose with no trade time.
    let (fake, mut gateway) = rig();
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    fake.options().close_only = true;
    // No trade follows the close, so this one is waited for to the end.
    gateway.patience.price = super::lookup::PRICE_WITHIN;
    let close_only = gateway.prices(&["AAPL"]).expect("close only");
    assert_eq!(close_only[0].basis, PriceBasis::PreviousClose);
    assert_eq!(close_only[0].previous_close, None);
    assert_eq!(close_only[0].trade_at_ms, None);
    assert!(!close_only[0].closed);
}

#[test]
fn international_quotes_and_quiet_streams_follow_their_own_exchange_hours() {
    // Wednesday 2026-12-16 01:30 UTC = 10:30 KST (KRX open) / Tue 20:30 EST (NY regular shut).
    const KRX_OPEN_NY_CLOSED: i64 = 1_797_384_600;
    // Saturday 2026-12-19 12:00 UTC: weekend everywhere.
    const SATURDAY_UTC: i64 = 1_797_681_600;
    // Thursday 2026-11-26 15:30 UTC = 10:30 EST: US Thanksgiving (US shut, Toronto open).
    const US_THANKSGIVING: i64 = 1_795_707_000;

    let krx = "000660@KRX.KRW.135790";
    let toronto = "RY@TSE.CAD.135791";
    let mexico = "AAPL@MEXI.MXN.38709041";

    // KRX open & NY closed: KRX and unknown foreign venue are open, US is closed.
    let (_fake, mut gateway) = rig();
    gateway.patience.now_ms = || KRX_OPEN_NY_CLOSED * 1_000;
    let prices = gateway.prices(&[krx, "AAPL", mexico]).expect("prices");
    let closed_of = |ticker: &str| {
        prices
            .iter()
            .find(|price| price.ticker == ticker)
            .expect(ticker)
            .closed
    };
    assert!(!closed_of(krx), "KRX is open at 10:30 KST");
    assert!(closed_of("AAPL"), "NYSE is closed at 20:30 EST");
    assert!(
        !closed_of(mexico),
        "unknown foreign venue must not be closed by New York hours on a weekday"
    );

    // NY open & KRX closed: KRX is closed, US is open.
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    let prices = gateway.prices(&[krx, "AAPL"]).expect("prices");
    assert!(
        prices.iter().find(|p| p.ticker == krx).unwrap().closed,
        "KRX is closed at 00:31 KST"
    );
    assert!(!prices.iter().find(|p| p.ticker == "AAPL").unwrap().closed);

    // Toronto follows Canadian holidays (open on US Thanksgiving).
    gateway.patience.now_ms = || US_THANKSGIVING * 1_000;
    let prices = gateway.prices(&[toronto, "AAPL"]).expect("prices");
    assert!(!prices.iter().find(|p| p.ticker == toronto).unwrap().closed);
    assert!(prices.iter().find(|p| p.ticker == "AAPL").unwrap().closed);

    // Unknown foreign venue is closed on weekends.
    gateway.patience.now_ms = || SATURDAY_UTC * 1_000;
    let prices = gateway.prices(&[mexico]).expect("prices");
    assert!(prices[0].closed);

    // Quiet kept stream for KRX retries when KRX is open (even though NY is closed).
    let (fake, gateway) = silent_rig(|| KRX_OPEN_NY_CLOSED * 1_000);
    gateway
        .bars(&newest(krx, Timeframe::MINUTE_5, 10))
        .expect("initial krx bars");
    std::thread::sleep(Duration::from_millis(300));
    gateway
        .bars(&newest(krx, Timeframe::MINUTE_5, 10))
        .expect("retried krx bars");
    assert_eq!(
        fake.requests_of("historical").len(),
        2,
        "KRX quiet stream must retry while KRX is open"
    );

    // Quiet kept stream for KRX stays put when KRX is closed (even though NY is open).
    let (fake, gateway) = silent_rig(|| MIDSESSION * 1_000);
    gateway
        .bars(&newest(krx, Timeframe::MINUTE_5, 10))
        .expect("initial krx bars");
    std::thread::sleep(Duration::from_millis(300));
    gateway
        .bars(&newest(krx, Timeframe::MINUTE_5, 10))
        .expect("kept krx bars");
    assert_eq!(
        fake.requests_of("historical").len(),
        1,
        "KRX quiet stream must not retry while KRX is closed"
    );
}

#[test]
fn a_share_with_no_data_has_no_price_and_no_error() {
    let (fake, gateway) = rig();
    fake.options().refuse_market_data = true;
    let prices = gateway.prices(&["AAPL"]).expect("not an error");
    assert!(prices.is_empty());
}

/// Only the markets the program had no line for are waiting. One it refuses for want of a
/// subscription has no price, however many lines are free.
#[test]
fn a_share_waits_for_a_line_only_when_the_lines_are_taken() {
    let (fake, gateway) = rig();
    fake.options().not_subscribed = std::collections::HashSet::from(["MSFT"]);
    let free = gateway.priced(&["AAPL", "MSFT", "SPY"]).expect("prices");
    assert_eq!(free.prices.len(), 2);
    assert_eq!(free.waiting, Vec::<String>::new());

    // Two lines for three shares, one without a subscription: nothing says MSFT is waiting.
    fake.options().lines_left = Some(2);
    let taken = gateway.priced(&["MSFT", "SPY", "BRK B"]).expect("some");
    assert_eq!(taken.waiting, ["BRK B"]);
    // The market that did get a line is read to the end.
    assert_eq!(taken.prices.len(), 1, "{taken:?}");

    // With none at all the round fails as a whole.
    fake.options().lines_left = Some(0);
    assert!(matches!(
        gateway.priced(&["AAPL", "SPY"]),
        Err(Error::Refused { code: 101, .. })
    ));
}

#[test]
fn an_unknown_share_is_refused_with_the_programs_code() {
    let (_fake, gateway) = rig();
    match gateway.bars(&newest("NOSUCH", Timeframe::MINUTE_5, 10)) {
        Err(Error::Refused { code, .. }) => assert_eq!(code, NO_SECURITY_DEFINITION),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_pacing_violation_comes_back_as_the_programs_refusal() {
    let (fake, gateway) = rig();
    fake.options().pacing_gap = Some(Duration::from_secs(30));
    gateway
        .bars(&newest("AAPL", Timeframe::MINUTE_5, 10))
        .expect("the first");
    match gateway.bars(&newest("MSFT", Timeframe::MINUTE_5, 10)) {
        Err(Error::Refused { code, .. }) => assert_eq!(code, PACING_VIOLATION),
        other => panic!("{other:?}"),
    }
}

#[test]
fn sixteen_panes_reuse_one_stream_and_release_both_subscription_and_bar_memory_when_idle() {
    let (fake, gateway) = rig();
    let gateway = std::sync::Arc::new(gateway);
    let callers = (0..16)
        .map(|_| {
            let gateway = gateway.clone();
            std::thread::spawn(move || newest_start(&gateway))
        })
        .collect::<Vec<_>>();
    for reader in callers {
        reader.join().unwrap();
    }
    let activity = gateway.activity();
    assert_eq!(
        (activity.connections, activity.live, activity.reused),
        (1, 1, 15)
    );
    assert_eq!(activity.active_live, 1);
    // Nobody asks for a while. Aged rather than waited for: with a short patience a busy computer
    // lets the stream go between two of the readers above.
    for live in gateway.live.lock().unwrap().values() {
        live.age(gateway.patience.idle);
    }
    let past = gateway
        .live
        .lock()
        .unwrap()
        .values()
        .next()
        .map(std::sync::Arc::downgrade)
        .unwrap();
    assert_eq!(fake.wait_for("cancel-historical", 1).len(), 1);
    let timeout = Instant::now() + Duration::from_secs(15);
    while past.upgrade().is_some() || gateway.activity().active_live != 0 {
        assert!(Instant::now() < timeout, "stopped reader still holds bars");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(gateway.live.lock().unwrap().is_empty());
    assert_eq!(fake.requests_of("historical").len(), 1);
    newest_start(&gateway);
    assert_eq!(gateway.activity().live, 2);
}

#[test]
fn same_symbol_after_a_port_change_never_reuses_an_old_stream_or_its_late_errors() {
    let (old, mut gateway) = rig();
    let client = gateway.client().unwrap();
    let first = newest_start(&gateway);
    let other = FakeTws::start("127.0.0.1:0").unwrap();
    other.set_now(MIDSESSION + 600);
    gateway.pinned = Some(Connection {
        host: "127.0.0.1".into(),
        port: Some(other.port()),
        reserved_lines: 0,
    });
    assert_eq!(newest_start(&gateway), first + 600_000);
    gateway.lost(&client);
    assert_eq!(newest_start(&gateway), first + 600_000);
    assert_eq!(gateway.activity().connections, 2);
    assert_eq!(gateway.activity().reused, 1);
    assert_eq!(old.requests_of("historical").len(), 1);
    assert_eq!(other.requests_of("historical").len(), 1);
}

#[test]
fn a_broker_refusal_pauses_further_history_without_blocking_cached_bars_or_quotes() {
    let (fake, gateway) = rig();
    fake.options().pacing_gap = Some(Duration::from_secs(60));
    let first = newest_start(&gateway);
    for ticker in ["MSFT", "SPY", "AAPL"] {
        let ask = newest(ticker, Timeframe::MINUTE_1, 21);
        assert!(matches!(
            gateway.bars(&ask),
            Err(Error::Refused { code: 162, .. })
        ));
    }
    assert_eq!(newest_start(&gateway), first);
    let quotes = gateway.prices(&["AAPL", "AAPL"]).unwrap();
    assert_eq!(quotes.len(), 1);
    let activity = gateway.activity();
    assert_eq!(fake.requests_of("historical").len(), 2);
    assert_eq!(fake.requests_of("market-data").len(), 1);
    assert_eq!((activity.refused, activity.backed_off), (1, 2));
    assert_eq!((activity.active_live, activity.active_quotes), (1, 0));
}

#[test]
fn option_chains_open_one_probe_then_bounded_batches_and_refusal_stops_at_the_probe() {
    let (fake, gateway) = rig();
    let contracts = contracts_of(&gateway);
    let symbols: Vec<_> = contracts.iter().map(String::as_str).collect();
    assert_eq!(gateway.option_marks(&symbols).unwrap().len(), 10);
    assert_eq!(fake.wait_for("cancel-market-data", 10).len(), 10);
    let activity = gateway.activity();
    // 1 probe + remaining 9 contracts fit inside one line_limit(0).min(20) batch.
    assert_eq!(
        (
            activity.quotes,
            activity.peak_quotes,
            activity.active_quotes
        ),
        (10, 9, 0)
    );
    fake.options().refuse_market_data = true;
    let error = gateway.option_marks(&symbols).expect_err("probe refused");
    assert!(
        matches!(error, Error::Refused { code: 354, .. }),
        "{error:?}"
    );
    assert_eq!(fake.requests_of("market-data").len(), 11);
    let activity = gateway.activity();
    assert_eq!(
        (activity.quotes, activity.active_quotes, activity.refused),
        (11, 0, 1)
    );

    // Max reserved_lines (50 -> line_limit = 15) caps batch_size to 15 even with 22 symbols.
    let fake_tight = FakeTws::start("127.0.0.1:0").expect("a free port");
    fake_tight.set_now(MIDSESSION);
    let tight = TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(fake_tight.port()),
        reserved_lines: super::MAX_RESERVED_LINES,
    });
    let many: Vec<String> = (0..22)
        .map(|i| format!("AAPL261218C{:08}", (150 + i * 5) * 1000))
        .collect();
    let many_refs: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(tight.option_marks(&many_refs).unwrap().len(), 22);
    assert_eq!(tight.activity().peak_quotes, 15, "{:?}", tight.activity());
}

#[test]
fn repeated_requests_for_the_same_intraday_window_are_spaced_apart() {
    let (fake, gateway) = rig();
    let start = Instant::now();
    for _ in 0..3 {
        gateway
            .bars(&BarsRequest {
                before_ms: Some(MIDSESSION * 1_000),
                ..newest("AAPL", Timeframe::MINUTE_30, 5)
            })
            .expect("bars");
    }
    let asked = fake.requests_of("historical");
    assert_eq!(asked.len(), 3);
    // Requests are spaced when they are sent; the fake notes when they arrive. A busy computer can
    // delay one arrival and not the next, so count from before the first was sent.
    for (n, request) in (0u32..).zip(&asked) {
        let after = request.at - start;
        assert!(after >= Duration::from_millis(450) * n, "{n}: {after:?}");
    }
}

fn wait_for_recovery(gateway: &TwsGateway, after: Instant) -> Instant {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let (link, probe) = gateway.chart_link(Instant::now());
        if probe {
            // No symbol search, explicit check or chart fetch triggers this.
            assert!(
                !gateway.chart_link(Instant::now()).1,
                "one probe for the whole grid"
            );
            gateway.probe_link();
        } else if !link.offline
            && let Some(at) = link.restored
            && at >= after
        {
            return at;
        }
        assert!(Instant::now() < deadline, "never recovered: {link:?}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn a_lost_connection_is_made_again() {
    let (fake, gateway) = rig();
    let request = newest("AAPL", Timeframe::MINUTE_5, 10);
    let before = gateway.bars(&request).unwrap();
    let since = Instant::now();
    fake.disconnect_all();
    fake.set_now(MIDSESSION + 600);
    let restored = wait_for_recovery(&gateway, since);
    let after = gateway.bars(&request).unwrap();
    assert!(start_ms(after.last().unwrap()) > start_ms(before.last().unwrap()));
    assert_eq!(fake.requests_of("historical").len(), 2);
    assert!(gateway.search("AAPL").is_ok());
    assert_eq!(
        gateway.chart_link(Instant::now()).0.restored,
        Some(restored)
    );
    assert!(fake.client_ids().len() >= 2, "{:?}", fake.client_ids());
}

#[test]
fn a_gateway_that_stays_open_restarts_lost_data_but_keeps_maintained_lines() {
    let (fake, gateway) = rig();
    let request = newest("AAPL", Timeframe::DAY_1, 10);
    gateway.bars(&request).unwrap();
    let original = gateway.generation();
    let since = Instant::now();
    fake.signal(1100);
    let deadline = Instant::now() + Duration::from_secs(4);
    while gateway.connected_generation().is_some() {
        assert!(Instant::now() < deadline, "1100 never reached the client");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(
        gateway.bars(&request),
        Err(super::Error::Disconnected)
    ));
    fake.signal(1102);
    wait_for_recovery(&gateway, since);
    gateway.bars(&request).unwrap();
    assert_eq!(gateway.generation(), original);
    assert_eq!(fake.requests_of("historical").len(), 1);
    // A fast loss and restore can both precede the next UI frame.
    let since = Instant::now();
    fake.signal(1100);
    fake.signal(1101);
    wait_for_recovery(&gateway, since);
    assert!(gateway.generation() > original);
    gateway.bars(&request).unwrap();
    gateway.bars(&request).unwrap();
    assert_eq!(fake.requests_of("historical").len(), 2);
    assert_eq!(fake.client_ids().len(), 1);
}

#[test]
fn manual_reload_reopens_only_the_requested_ticker_and_interval_once() {
    let (fake, gateway) = rig();
    let apple = newest("AAPL", Timeframe::DAY_1, 10);
    let other = newest("AAPL", Timeframe::MINUTE_5, 10);
    let msft = newest("MSFT", Timeframe::DAY_1, 10);
    for req in [&apple, &other, &msft] {
        gateway.bars(req).unwrap();
    }
    let since = Instant::now();
    for _ in 0..2 {
        gateway.expire_bars("AAPL", Timeframe::DAY_1, since);
        for req in [&apple, &other, &msft] {
            gateway.bars(req).unwrap();
        }
    }
    assert_eq!(fake.requests_of("historical").len(), 4);
}

#[test]
fn a_connection_closed_by_the_program_after_a_few_requests_fails_cleanly() {
    let (fake, gateway) = rig();
    fake.options().drop_after = Some(3);
    let mut saw_error = false;
    for ticker in ["AAPL", "MSFT", "SPY", "AAPL"] {
        if gateway
            .bars(&newest(ticker, Timeframe::MINUTE_30, 5))
            .is_err()
        {
            saw_error = true;
            break;
        }
    }
    assert!(saw_error);
}

#[test]
fn a_program_that_quit_is_answered_with_an_error_and_not_waited_on() {
    let (fake, gateway) = rig();
    // A chart is open: its newest bars are kept live.
    gateway
        .bars(&newest("AAPL", Timeframe::MINUTE_5, 10))
        .expect("bars");
    fake.stop();
    std::thread::sleep(Duration::from_secs(8));
    for ask in 0..3 {
        let began = Instant::now();
        let answer = gateway.bars(&newest("AAPL", Timeframe::HOUR_1, 10));
        assert!(
            began.elapsed() < Duration::from_secs(15),
            "ask {ask} waited {:?}",
            began.elapsed()
        );
        assert!(answer.is_err(), "ask {ask} answered with the program gone");
    }
}

#[test]
fn a_program_started_again_is_found_again() {
    let (fake, gateway) = rig();
    let port = fake.port();
    gateway
        .bars(&newest("AAPL", Timeframe::MINUTE_5, 10))
        .expect("bars");
    fake.stop();
    drop(fake);
    assert!(gateway.search("AAPL").is_err());
    let again = FakeTws::start(&format!("127.0.0.1:{port}")).expect("the port is free again");
    again.set_now(MIDSESSION);
    // The failure is remembered for a few seconds, so that a busy chart does not knock on a closed
    // door; after that the next ask finds the program.
    let deadline = Instant::now() + Duration::from_secs(15);
    while gateway.search("AAPL").is_err() {
        assert!(Instant::now() < deadline, "never found the program again");
        std::thread::sleep(Duration::from_millis(500));
    }
    assert_eq!(again.client_ids().len(), 1);
}

#[test]
fn many_callers_at_once_are_all_answered() {
    let (_fake, gateway) = rig();
    let gateway = std::sync::Arc::new(gateway);
    let began = Instant::now();
    let callers: Vec<_> = (0..6)
        .map(|caller| {
            let gateway = gateway.clone();
            std::thread::spawn(move || {
                for round in 0..3 {
                    let ticker = ["AAPL", "MSFT", "SPY"][(caller + round) % 3];
                    let length = [
                        Timeframe::MINUTE_5,
                        Timeframe::MINUTE_30,
                        Timeframe::MINUTE_15,
                    ][(caller + round) % 3];
                    gateway.bars(&newest(ticker, length, 20)).expect("bars");
                    gateway.search(ticker).expect("search");
                    gateway.prices(&[ticker]).expect("prices");
                }
            })
        })
        .collect();
    for caller in callers {
        caller.join().expect("a caller panicked");
    }
    // Spaced history requests are shared: 6 callers x 3 rounds of one request each, 0.45 s apart.
    assert!(
        began.elapsed() < Duration::from_secs(60),
        "{:?}",
        began.elapsed()
    );
}

#[test]
fn a_class_share_is_found_by_the_spelling_the_program_uses() {
    let (_fake, gateway) = rig();
    // The program matches on its own spelling: a dot finds nothing, a space finds the share.
    assert!(gateway.search("BRK.B").expect("search").is_empty());
    let found = gateway.search("BRK B").expect("search");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].ticker, "BRK B");
}

#[test]
fn an_account_with_no_market_data_is_told_so_by_a_chart() {
    let (fake, gateway) = rig();
    fake.options().refuse_market_data = true;
    let error = gateway
        .bars(&newest("AAPL", Timeframe::MINUTE_5, 10))
        .expect_err("no data for this account");
    assert!(
        matches!(&error, Error::Refused { message, .. } if message.contains("permissions")),
        "{error:?}"
    );
}

#[test]
fn an_option_is_listed_marked_and_charted_by_its_occ_symbol() {
    let (fake, gateway) = rig();
    let expiries = gateway.option_expiries("AAPL").expect("dates");
    // 2026-12-18 and 2027-01-15.
    assert_eq!(expiries, [20_805, 20_833]);
    let contracts = gateway
        .option_contracts("AAPL", expiries[0])
        .expect("contracts");
    assert_eq!(contracts.len(), 10);
    let call = contracts
        .iter()
        .find(|symbol| option::parse(symbol).is_some_and(|c| c.right == Right::Call))
        .expect("a call");
    let put = contracts
        .iter()
        .find(|symbol| option::parse(symbol).is_some_and(|c| c.right == Right::Put))
        .expect("a put");

    let marks = gateway.option_marks(&[call, put]).expect("marks");
    let open_interest: Vec<_> = marks.iter().map(|mark| mark.open_interest).collect();
    assert_eq!(
        open_interest,
        [Some(300), Some(200)],
        "each on its own tick"
    );
    assert!(
        marks
            .iter()
            .all(|mark| mark.bid < mark.ask && mark.volume == Some(25))
    );

    let bars = gateway
        .bars(&newest(call, Timeframe::MINUTE_30, 4))
        .expect("bars");
    assert_eq!(bars.len(), 4);
    assert_eq!(fake.requests_of("option-parameters").len(), 1);
}

fn contracts_of(gateway: &TwsGateway) -> Vec<String> {
    gateway.option_contracts("AAPL", 20_805).expect("contracts")
}

#[test]
fn delayed_options_are_marked_though_the_program_says_they_are_delayed() {
    let (fake, gateway) = rig();
    fake.options().delayed_only = true;
    let contracts = contracts_of(&gateway);
    let asked: Vec<&str> = contracts.iter().map(String::as_str).collect();
    let marks = gateway.option_marks(&asked).expect("marks");
    assert_eq!(marks.len(), asked.len());
    assert!(
        marks
            .iter()
            .all(|mark| mark.bid.is_some() && mark.open_interest.is_some())
    );
    // Every stream is given back: the program lets a connection hold some 100.
    fake.wait_for("cancel-market-data", asked.len());
}

#[test]
fn a_contract_with_no_quote_has_no_bid_or_ask() {
    let (fake, gateway) = rig();
    fake.options().untraded_options = true;
    let contracts = contracts_of(&gateway);
    let marks = gateway.option_marks(&[&contracts[0]]).expect("marks");
    assert_eq!(
        (marks[0].bid, marks[0].ask, marks[0].last),
        (None, None, None)
    );
}

#[test]
fn an_account_refused_market_data_still_lists_contracts_without_waiting() {
    let (fake, gateway) = rig();
    fake.options().refuse_market_data = true;
    let contracts = contracts_of(&gateway);
    assert_eq!(contracts.len(), 10);
    let started = Instant::now();
    let error = gateway
        .option_marks(&[&contracts[0]])
        .expect_err("probe refused");
    assert!(
        matches!(error, Error::Refused { code: 354, .. }),
        "{error:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "a refusal ends the wait"
    );
}

/// A gateway that gives up on a kept request after `quiet` of silence, with the market's clock at
/// `now_ms`, against a program that answers history and then says nothing.
fn silent_rig(now_ms: fn() -> i64) -> (FakeTws, TwsGateway) {
    let (fake, mut gateway) = rig();
    fake.options().silent_updates = true;
    gateway.patience = Patience {
        quiet: Duration::from_millis(200),
        now_ms,
        ..Patience::default()
    };
    (fake, gateway)
}

fn newest_start(gateway: &TwsGateway) -> i64 {
    let bars = gateway
        .bars(&newest("AAPL", Timeframe::MINUTE_5, 40))
        .expect("bars");
    start_ms(bars.last().expect("a bar"))
}

#[test]
fn a_live_request_that_says_nothing_is_asked_again() {
    let (fake, gateway) = silent_rig(|| MIDSESSION * 1000);
    let first = newest_start(&gateway);
    fake.set_now(MIDSESSION + 600);
    std::thread::sleep(Duration::from_millis(300));

    assert_eq!(newest_start(&gateway), first + 600_000);
    assert_eq!(fake.requests_of("historical").len(), 2);
    // The one replaced is given back: the program limits what a connection streams.
    fake.wait_for("cancel-historical", 1);
}

/// A shut market updates nothing, which is no reason to ask again: after the close, after a half
/// day's early one, and on a holiday.
#[test]
fn a_live_request_is_kept_through_the_quiet_of_a_shut_market() {
    let shut: [fn() -> i64; 3] = [
        || AFTER_CLOSE * 1000,
        // 2026-12-24 13:31:30 in New York.
        || (MIDSESSION + 8 * 86_400 + 3 * 3_600) * 1000,
        // 2026-12-25 10:31:30, a Friday.
        || (MIDSESSION + 9 * 86_400) * 1000,
    ];
    for now_ms in shut {
        let (fake, gateway) = silent_rig(now_ms);
        newest_start(&gateway);
        std::thread::sleep(Duration::from_millis(300));
        newest_start(&gateway);

        assert_eq!(fake.requests_of("historical").len(), 1, "{}", now_ms());
    }
}

#[test]
fn a_silent_request_that_cannot_be_replaced_keeps_its_bars() {
    let (fake, gateway) = silent_rig(|| MIDSESSION * 1000);
    let first = newest_start(&gateway);
    fake.options().pacing_gap = Some(Duration::from_secs(60));
    std::thread::sleep(Duration::from_millis(300));

    assert_eq!(newest_start(&gateway), first);
    // Not tried again until it has been quiet for as long once more.
    assert_eq!(newest_start(&gateway), first);
    assert_eq!(fake.requests_of("historical").len(), 2);
}

#[test]
#[ignore = "waits for the actual historical reply deadline on a local socket"]
fn a_missing_history_reply_times_out_and_frees_the_page() {
    let (fake, gateway) = rig();
    fake.options().silent_history = true;
    let page = BarsRequest {
        before_ms: Some(MIDSESSION * 1_000),
        ..newest("SPY", Timeframe::DAY_1, 200)
    };
    let start = Instant::now();
    let error = gateway.bars(&page).expect_err("a missing response");
    eprintln!("silent history: {error:?} after {:?}", start.elapsed());
    assert!(matches!(error, Error::TimedOut));
    assert!(start.elapsed() < Duration::from_secs(21));
    assert!(matches!(gateway.bars(&page), Err(Error::TimedOut)));
    assert_eq!(fake.requests_of("historical").len(), 1);
    fake.options().silent_history = false;
    std::thread::sleep(Duration::from_millis(3100));
    assert!(!gateway.bars(&page).unwrap().is_empty());
}

/// Exercise the actual chart workers and ibapi framing against the local simulator.
/// Run alone because it configures the process-wide provider for the test.
#[test]
#[ignore = "isolated simulated IB Gateway desktop timing, no broker account"]
fn weekly_desk_over_simulated_gateway() {
    use crate::host::pine::chart::{ChartFrame, ChartRuns, Series};
    use crate::model::study_templates::Starter;
    use local_charts_market_core::{DataSource, market::session::SessionMode};
    use local_charts_pine::compiler::program::SymbolInfo;

    let (fake, _) = rig();
    if std::env::var_os("LOCAL_CHARTS_CURRENT_CLOCK").is_some() {
        fake.set_now(crate::clock::now_ms() / 1_000);
    }
    let connection = Connection {
        host: "127.0.0.1".into(),
        port: Some(fake.port()),
        reserved_lines: 0,
    };
    crate::service::ibkr::apply(connection);
    let start = Instant::now();
    let check = |tf: Timeframe| {
        let ctx = eframe::egui::Context::default();
        let market = local_charts_market_core::VenueSymbol::new(DataSource::Ibkr, "SPY")
            .in_session(SessionMode::Hours24)
            .for_timeframe(tf);
        let first = crate::service::ibkr::first_history(&market, tf, 500)
            .transpose()
            .unwrap();
        if let Some(head) = &first {
            eprintln!(
                "first paint {tf:?}: {} bars {:?}, {} history pages",
                head.len(),
                start.elapsed(),
                crate::service::ibkr::activity().pages
            );
            assert!(head.len() > 200 && head.len() < 500);
        }
        let bars = crate::service::fetch_klines_live(&market, tf, 500)
            .unwrap()
            .candles;
        if let Some(head) = first {
            assert!(
                bars.ends_with(&head),
                "first visible buckets changed when older data arrived"
            );
        }
        eprintln!(
            "chart {tf:?}: {} bars {:?}, {} history pages",
            bars.len(),
            start.elapsed(),
            crate::service::ibkr::activity().pages
        );
        assert!(bars.len() >= 200);
        let chart = ChartFrame {
            series: Series {
                adjusted_history: None,
                symbol: SymbolInfo::of_market(DataSource::Ibkr, "SPY", market.session()),
                timeframe: Some(tf),
                construction: None,
                bar_seconds: None,
            },
            bars: &bars,
            theme: Default::default(),
            visible_range: None,
            replayed: false,
        };
        let studies = Starter::Desk.studies(tf).scripts;
        let mut runs = ChartRuns::default();
        let mut done = std::collections::HashSet::new();
        let mut last_report = Instant::now();
        loop {
            runs.update(&ctx, &chart, &studies);
            for s in &studies {
                if let Some(diagnostic) = runs.error(s.id) {
                    panic!("study {} failed: {diagnostic:?}", s.id);
                }
                if let Some(output) = runs.output(s.id)
                    && done.insert(s.id)
                {
                    eprintln!(
                        "study {tf:?} {} {:?} plots={} latest={:?}",
                        s.id,
                        start.elapsed(),
                        output.plots.len(),
                        output
                            .plots
                            .iter()
                            .map(|p| p.values.iter().next_back().flatten())
                            .collect::<Vec<_>>()
                    );
                }
            }
            if studies
                .iter()
                .filter(|s| s.visible)
                .all(|s| done.contains(&s.id))
            {
                break;
            }
            if last_report.elapsed() > Duration::from_secs(3) {
                eprintln!(
                    "elapsed {:?}, pages {}, finished {:?}",
                    start.elapsed(),
                    crate::service::ibkr::activity().pages,
                    done
                );
                last_report = Instant::now();
            }
            assert!(
                start.elapsed() < Duration::from_secs(50),
                "{tf:?} indicators never completed"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        eprintln!(
            "all studies {tf:?} {:?}, {} history pages",
            start.elapsed(),
            crate::service::ibkr::activity().pages
        );
        for script in studies.iter().filter(|s| s.source.contains("First SMA")) {
            let plots = &runs.output(script.id).unwrap().plots;
            assert_eq!(plots.len(), 4);
            assert!(
                plots
                    .iter()
                    .all(|p| p.values.iter().next_back().flatten().is_some())
            );
        }
    };
    if std::env::var_os("LOCAL_CHARTS_THREE_PANES").is_some() {
        std::thread::scope(|scope| {
            scope.spawn(|| check(Timeframe::MINUTE_1));
            scope.spawn(|| check(Timeframe::MINUTE_15));
            check(Timeframe::WEEK_1);
        });
    } else {
        check(Timeframe::WEEK_1);
    }
    let activity = crate::service::ibkr::activity();
    for item in fake.requests_of("historical") {
        eprintln!("History {}", item.detail);
    }
    eprintln!("Gateway requests {activity:?}");
    assert_eq!(activity.quotes, 0);
    assert_eq!(activity.refused, 0);
}

#[test]
fn a_krw_contract_round_trips_through_symbol_search_bars_and_a_single_quote() {
    use local_charts_market_core::market::ibkr_listing::Listing;
    let (fake, gateway) = rig();
    let found = gateway.search("HYNIX").unwrap();
    assert_eq!(found.len(), 1);
    let stock = &found[0];
    assert_eq!(stock.ticker, "000660");
    assert_eq!(stock.exchange, "KRX");
    assert_eq!(stock.currency, "KRW");
    assert_eq!(stock.con_id, 135_790);
    assert_eq!(gateway.search("hynix").unwrap(), found);
    assert_eq!(fake.requests_of("search").len(), 1);
    assert!(fake.requests_of("market-data").is_empty());
    let id = Listing::id(
        &stock.ticker,
        &stock.exchange,
        &stock.currency,
        stock.con_id,
    )
    .unwrap();
    let contract = super::bars::contract(&id);
    assert_eq!(contract.contract_id, stock.con_id);
    assert_eq!(contract.currency.to_string(), "KRW");
    assert_eq!(contract.primary_exchange.to_string(), "KRX");
    let bars = gateway.bars(&newest(&id, Timeframe::MINUTE_1, 10)).unwrap();
    assert!(!bars.is_empty());
    let prices = gateway.prices(&[&id]).unwrap();
    assert_eq!(prices.len(), 1);
    assert_eq!(prices[0].ticker, id);
    assert_eq!(fake.requests_of("market-data").len(), 1);
    assert_eq!(fake.wait_for("cancel-market-data", 1).len(), 1);
}

/// Time the app's actual chart workers, TCP client and historical readers against
/// deterministic data. Use a separate process for each sample, with no other tests.
#[test]
#[ignore = "offline timing probe with a fresh loopback Gateway"]
fn offline_eight_daily_charts() {
    eight_daily_charts(Duration::ZERO);
}

#[test]
#[ignore = "timed loopback workload with concurrent delayed replies"]
fn offline_eight_slow_charts() {
    eight_daily_charts(Duration::from_millis(350));
}

fn eight_daily_charts(latency: Duration) {
    use crate::service::work_queue::start_for;
    use local_charts_market_core::DataSource;
    use std::sync::Arc;

    let (fake, mut gateway) = rig();
    fake.options().history_latency = latency;
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    let gateway = Arc::new(gateway);
    let symbols = [
        "AAPL",
        "MSFT",
        "BRK.B",
        "SPY",
        "000660@KRX.KRW.135790",
        "RY@TSE.CAD.135791",
        "AAPL@MEXI.MXN.38709041",
        "ZQXH7@IBIS.EUR.986456",
    ];
    let run = |phase: &str, symbols: &[&'static str], tf: Timeframe| {
        let before = fake.requests_of("historical").len();
        let start = Instant::now();
        let jobs: Vec<_> = symbols
            .iter()
            .map(|&symbol| {
                let gateway = gateway.clone();
                start_for(DataSource::Ibkr, None, move || {
                    let scheduled = start.elapsed();
                    let bars = gateway
                        .bars(&newest(symbol, tf, 300))
                        .unwrap_or_else(|e| panic!("{symbol}: {e:?}"));
                    assert!(!bars.is_empty(), "{symbol}");
                    assert!(bars.windows(2).all(|w| start_ms(&w[0]) < start_ms(&w[1])));
                    (start.elapsed(), scheduled)
                })
            })
            .collect();
        let mut times: Vec<_> = jobs
            .into_iter()
            .map(|job| job.wait().expect("history"))
            .collect();
        times.sort();
        let calls = fake.requests_of("historical").len() - before;
        eprintln!(
            "charts {phase}: n={} first={:.2?} median={:.2?} last={:.2?} latest_start={:.2?} wire={calls}",
            times.len(),
            times[0].0,
            times[(times.len() - 1) / 2].0,
            times.last().unwrap().0,
            times.iter().map(|x| x.1).max().unwrap()
        );
        calls
    };
    assert_eq!(run("cold", &symbols, Timeframe::DAY_1), 8);
    assert_eq!(run("return", &symbols, Timeframe::DAY_1), 0);
    assert_eq!(run("change", &symbols[..1], Timeframe::MINUTE_5), 1);
    assert_eq!(run("second change", &symbols[1..2], Timeframe::MINUTE_5), 1);
    assert_eq!(run("shared", &["SPY"; 8], Timeframe::MINUTE_5), 1);
}

#[test]
fn every_chart_of_a_market_shares_one_live_price_and_a_continuous_future_follows_its_front_contract()
 {
    use crate::service::notify::Notify;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    const ROOT: &str = "MES@CME.USD.CONTFUT.711280073";
    let (fake, gateway) = rig();
    let gateway = Arc::new(gateway);
    let told = Arc::new(AtomicUsize::new(0));
    let ask = |ticker: &str, reader: u64| {
        let told = Arc::clone(&told);
        gateway.live_feed(ticker, reader, move || {
            Notify::new(move || {
                told.fetch_add(1, Ordering::SeqCst);
            })
        })
    };
    // It never makes the connection itself.
    assert_eq!(ask("AAPL", 1), super::LiveFeed::default());
    assert!(fake.requests_of("market-data").is_empty());
    gateway.check().expect("connected");
    for ticker in ["AAPL", ROOT] {
        let begun = Instant::now();
        let feed = loop {
            // Two tabs, one line.
            let _ = ask(ticker, 1);
            let feed = ask(ticker, 2);
            if feed.price.is_some() || begun.elapsed() > Duration::from_secs(10) {
                break feed;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(feed.price.is_some_and(|live| live.price > 0.0), "{ticker}");
        assert!(!feed.delayed);
    }
    assert_eq!(fake.requests_of("market-data").len(), 2);
    assert_eq!(gateway.lines.open(), 2);
    assert!(told.load(Ordering::SeqCst) >= 2, "both tabs are told");
    // The bars' connection going away takes the lines with it.
    gateway.stop_live();
    let begun = Instant::now();
    while fake.requests_of("cancel-market-data").len() < 2 {
        assert!(begun.elapsed() < Duration::from_secs(10), "lines close");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn alert_health_does_not_claim_live_trades_for_untimed_gateway_prices() {
    use crate::model::alert::{
        AlertAsset, AlertCondition, AlertRuntimeHealth, AlertRuntimeOwner, PriceAlert,
        health::Coverage,
    };
    use crate::service::{notify::Notify, watchlist_quotes::WatchlistQuoteBook};
    use local_charts_market_core::{DataSource, InstrumentId};

    let (fake, mut gateway) = rig();
    let now = MIDSESSION * 1_000;
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    let gateway = std::sync::Arc::new(gateway);
    gateway.check().expect("connected to the fake TWS");
    let markets = [
        "EUR.USD@IDEALPRO.USD.CASH.12087792",
        "BTC@PAXOS.USD.CRYPTO.479624278",
        "SPX@CBOE.USD.IND.416904",
    ]
    .map(|ticker| InstrumentId::new(DataSource::Ibkr, ticker));
    let book = WatchlistQuoteBook::default();
    let updates = book.alerts().listen(
        markets.iter().map(InstrumentId::key).collect(),
        Notify::new(|| {}),
    );
    gateway.alert_prices.replace(&book, &markets);
    let health = AlertRuntimeHealth {
        owner: AlertRuntimeOwner::App,
        heartbeat_ms: Some(now),
        ..Default::default()
    };
    for market in &markets {
        let start = Instant::now();
        loop {
            let feed = gateway.live_feed(&market.symbol, 1, || Notify::new(|| {}));
            if feed.price.is_some() {
                assert!(!feed.delayed);
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no chart price for {}",
                market.symbol
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // A price and a separate clock on the wire are not a timed trade.
        assert!(updates.try_recv().is_err());
        let mut alert = PriceAlert::new(
            AlertAsset::new(market.clone(), "sample", "sample"),
            AlertCondition::Crosses { target: 2. },
            now - 120_000,
        );
        assert!(alert.history_supported(), "{}", market.symbol);
        assert_eq!(health.coverage(&alert, now), Coverage::Waiting);
        alert.progress.through_ms = Some(now - 30_000);
        assert_eq!(health.coverage(&alert, now), Coverage::CompletedBars);
    }
    assert_eq!(fake.requests_of("market-data").len(), 3);
    gateway.stop_live();
}

#[test]
fn a_market_without_live_data_is_said_to_be_late_and_gives_no_live_price() {
    use crate::service::notify::Notify;
    let (fake, gateway) = rig();
    fake.options().delayed_only = true;
    let gateway = std::sync::Arc::new(gateway);
    gateway.check().expect("connected");
    let begun = Instant::now();
    loop {
        let feed = gateway.live_feed("AAPL", 1, || Notify::new(|| {}));
        assert_eq!(feed.price, None);
        if feed.delayed && begun.elapsed() > Duration::from_millis(500) {
            break;
        }
        assert!(begun.elapsed() < Duration::from_secs(10), "it says so");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn data_taken_by_another_session_is_said_and_comes_back_with_the_candles_it_missed() {
    use crate::service::notify::Notify;
    let (fake, gateway) = rig();
    let gateway = std::sync::Arc::new(gateway);
    let candles = newest("AAPL", Timeframe::MINUTE_5, 10);
    gateway.bars(&candles).unwrap();
    let until = |what: &str, met: &dyn Fn(super::LiveFeed) -> bool| {
        let begun = Instant::now();
        while !met(gateway.live_feed("AAPL", 1, || Notify::new(|| {}))) {
            assert!(begun.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    until("a price comes", &|feed| feed.price.is_some() && !feed.taken);
    let generation = gateway.generation();
    let since = Instant::now();
    fake.options().data_taken = true;
    until("it says so", &|feed| feed.taken && feed.price.is_none());
    // The candles there are stay, and nothing is asked for over and over.
    gateway.bars(&candles).unwrap();
    assert_eq!(fake.requests_of("historical").len(), 1);
    assert_eq!(fake.requests_of("market-data").len(), 1);
    assert!(
        gateway
            .chart_link(Instant::now())
            .0
            .restored
            .is_none_or(|at| at < since)
    );

    fake.options().data_taken = false;
    until("prices come back", &|feed| {
        feed.price.is_some() && !feed.taken
    });
    let restored = gateway.chart_link(Instant::now()).0.restored;
    assert!(restored.is_some_and(|at| at > since), "charts read again");
    gateway.bars(&candles).unwrap();
    assert_eq!(fake.requests_of("historical").len(), 2, "once");
    assert_eq!(gateway.generation(), generation, "over the same connection");
    assert_eq!(fake.client_ids().len(), 1);
}

/// The gateway as it was read before pages were long and shared: 2,000 bars at the most, each page
/// a request of its own.
struct PageByPage {
    gateway: TwsGateway,
    /// Nothing is answered, which is how the venue learns to read in short pages.
    silent: std::sync::atomic::AtomicBool,
}

impl Gateway for PageByPage {
    fn check(&self) -> Result<(), Error> {
        self.gateway.check()
    }
    fn bars(&self, request: &BarsRequest<'_>) -> Result<Vec<Bar>, Error> {
        if self.silent.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(Error::TimedOut);
        }
        match request.before_ms {
            Some(_) => {
                assert!(request.count <= 2_000);
                super::bars::dated_page(&self.gateway, request)
            }
            None => self.gateway.bars(request),
        }
    }
    fn search(&self, _: &str) -> Result<Vec<local_charts_market::ports::gateway::Share>, Error> {
        unreachable!()
    }
    fn priced(&self, _: &[&str]) -> Result<local_charts_market::ports::gateway::Priced, Error> {
        unreachable!()
    }
    fn option_expiries(&self, _: &str) -> Result<Vec<i64>, Error> {
        unreachable!()
    }
    fn option_contracts(&self, _: &str, _: i64) -> Result<Vec<String>, Error> {
        unreachable!()
    }
    fn option_marks(
        &self,
        _: &[&str],
    ) -> Result<Vec<local_charts_market::ports::gateway::OptionMark>, Error> {
        unreachable!()
    }
}

/// Every chart and study reads the same candles from long, shared pages as from short ones asked
/// one by one: any session, length and depth, live and cut anywhere in the past.
#[test]
fn long_shared_pages_give_the_candles_of_short_ones() {
    use local_charts_market::ports::fakes::{FixedClock, Rig};
    use local_charts_market::venue::candles::{CandleRequest, CandleSource};
    use local_charts_market::venues::Venues;
    use local_charts_market_core::market::session::SessionMode;
    use local_charts_market_core::{DataSource, VenueSymbol};
    use std::sync::Arc;
    const NAMES: [&str; 6] = ["QAAA", "QAAB", "QAAM", "QAAN", "QAAO", "QAAP"];

    for (moment, seed) in [
        (MIDSESSION, 1_u64),
        (AFTER_CLOSE, 2),
        (MIDSESSION + 43_200, 3),
    ] {
        let (fake, mut shared) = rig();
        fake.set_now(moment);
        {
            let mut options = fake.options();
            options.around_the_clock = true;
            options.silent_updates = true;
            for (name, age) in [
                ("QAAM", 40),
                ("QAAN", 700),
                ("QAAO", 2_600),
                ("QAAP", 6_000),
            ] {
                options.listed.insert(name, (age, Some(Duration::ZERO)));
            }
        }
        let clock = match seed {
            1 => || MIDSESSION * 1_000,
            2 => || AFTER_CLOSE * 1_000,
            _ => || (MIDSESSION + 43_200) * 1_000,
        };
        shared.patience.now_ms = clock;
        drop(shared.meter.pace.unpaced());
        let mut short = TwsGateway::at(shared.pinned.clone().unwrap());
        short.patience.now_ms = clock;
        drop(short.meter.pace.unpaced());
        let venues = |gateway: Arc<dyn Gateway>| {
            let mut context = Rig::new().context();
            context.clock = Arc::new(FixedClock::at(moment * 1_000));
            context.gateway = gateway;
            Venues::new(&context)
        };
        let shared = Arc::new(shared);
        let new = venues(shared.clone());
        let short = Arc::new(PageByPage {
            gateway: short,
            silent: true.into(),
        });
        let old = venues(short.clone());
        for name in NAMES {
            for length in [
                Timeframe::MINUTE_1,
                Timeframe::MINUTE_5,
                Timeframe::MINUTE_15,
                Timeframe::MINUTE_30,
                Timeframe::DAY_1,
            ] {
                let market = VenueSymbol::new(DataSource::Ibkr, name);
                let page = CandleRequest::between(&market, length, 0, moment * 1_000, 3_000);
                assert!(old.ibkr.fetch_candles(&page).is_err());
            }
        }
        short
            .silent
            .store(false, std::sync::atomic::Ordering::Relaxed);

        let mut state = seed;
        let mut random = |below: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) % below
        };
        let (mut whole, mut empty, mut failed) = (0, 0, 0);
        for case in 0..120 {
            let name = NAMES[random(6) as usize];
            let length = [
                Timeframe::MINUTE_1,
                Timeframe::MINUTE_5,
                Timeframe::MINUTE_15,
                Timeframe::MINUTE_30,
                Timeframe::HOUR_1,
                Timeframe::HOUR_4,
                Timeframe::DAY_1,
                Timeframe::DAY_1,
                Timeframe::WEEK_1,
                Timeframe::MONTH_1,
            ][random(10) as usize];
            let session = [
                SessionMode::Regular,
                SessionMode::Extended,
                SessionMode::Hours23,
                SessionMode::Hours24,
            ][random(4) as usize];
            // Days that hold the extended hours have a stream and pages of their own.
            let session = if !length.is_intraday() && random(3) == 0 {
                SessionMode::ExtendedDays
            } else {
                session
            };
            let market = VenueSymbol::new(DataSource::Ibkr, name).in_session(session);
            let count = [1, 40, 500, 1_000, 2_300, 5_000][random(6) as usize];
            let now = moment * 1_000;
            let days = [2, 30, 900, 4_000][random(4) as usize];
            let back = random(86_400_000 * days) as i64;
            let request = match random(4) {
                0 => CandleRequest::latest(&market, length, count),
                1 => CandleRequest::between(&market, length, 0, now + 1, count),
                // Where an oldest candle begins, as a chart pages back, and anywhere at all.
                2 => {
                    let end = (now - back).div_euclid(86_400_000) * 86_400_000;
                    CandleRequest::between(&market, length, 0, end, count)
                }
                _ => CandleRequest::between(&market, length, 0, now - back, count),
            };
            let label = format!("seed {seed} case {case}: {name} {session:?} {request:?}");
            let expected = old.ibkr.fetch_candles(&request);
            let candles = new.ibkr.fetch_candles(&request);
            match (&candles, &expected) {
                (Ok(candles), Ok(expected)) => {
                    let differs = candles.iter().zip(expected).position(|(a, b)| a != b);
                    assert_eq!(
                        (candles.len(), differs),
                        (expected.len(), None),
                        "{label}: from {:?} instead of {:?}",
                        candles.first(),
                        expected.first()
                    );
                    if let CandleRequest {
                        span: local_charts_market::venue::candles::Span::Between { end_ms, .. },
                        ..
                    } = request
                    {
                        assert!(candles.iter().all(|c| c.open_time < end_ms), "{label}");
                    }
                    whole += usize::from(!candles.is_empty());
                    empty += usize::from(candles.is_empty());
                }
                // The client cannot read the first days of 1970, where a very long window can
                // begin; the message names the day.
                (Err(error), Err(expected)) => {
                    assert_eq!(
                        std::mem::discriminant(&error.kind),
                        std::mem::discriminant(&expected.kind),
                        "{label}: {error:?} instead of {expected:?}"
                    );
                    failed += 1;
                }
                _ => panic!("{label}: {candles:?} instead of {expected:?}"),
            }
        }
        assert!(
            whole > 80 && failed < 10,
            "{whole} answers, {empty} empty, {failed} failed"
        );
        assert!(shared.activity().reused > 0 || shared.activity().pages > 0);
    }
}

/// A stock whose years before the listing are never answered still gets the days it has, for one
/// request more: the shorter one is not given the failure of the longer.
#[test]
fn a_long_read_of_days_that_is_never_answered_costs_one_shorter_request() {
    use local_charts_market::ports::fakes::{FixedClock, Rig};
    use local_charts_market::venue::candles::{CandleRequest, CandleSource};
    use local_charts_market::venues::Venues;
    use local_charts_market_core::{DataSource, VenueSymbol};
    use std::sync::Arc;
    let (fake, mut gateway) = rig();
    fake.options().around_the_clock = true;
    fake.options().listed.insert("QAAM", (2_600, None));
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    let mut context = Rig::new().context();
    context.clock = Arc::new(FixedClock::at(MIDSESSION * 1_000));
    context.gateway = Arc::new(gateway);
    let venues = Venues::new(&context);
    let market = VenueSymbol::new(DataSource::Ibkr, "QAAM");
    let study = CandleRequest::between(&market, Timeframe::DAY_1, 0, MIDSESSION * 1_000 + 1, 6_000);
    let days = venues.ibkr.fetch_candles(&study).map(|days| days.len());
    let requests = fake.requests_of("historical").len();
    assert!(
        days.as_ref().is_ok_and(|days| *days > 1_500) && requests == 2,
        "{days:?} after {requests} requests"
    );
}

/// The program names the series it answers with and then sends its bars.
#[test]
fn a_notice_about_the_series_of_a_crypto_market_does_not_end_its_request() {
    use local_charts_market_core::market::ibkr_listing::{Kind, Listing};
    let (fake, gateway) = rig();
    fake.options().update_every = Duration::from_millis(50);
    let found = gateway.search("BTC").unwrap();
    let btc = found.iter().find(|s| s.kind == Kind::Crypto).unwrap();
    let id = Listing::id_for(
        btc.kind,
        &btc.ticker,
        &btc.exchange,
        &btc.currency,
        btc.con_id,
    );
    let id = id.unwrap();
    for length in [Timeframe::MINUTE_5, Timeframe::DAY_1] {
        let page = gateway.bars(&BarsRequest {
            before_ms: Some(MIDSESSION * 1_000 - 86_400_000),
            ..newest(&id, length, 10)
        });
        assert!(page.unwrap().len() >= 10, "{length:?}");
    }
    let stream = newest(&id, Timeframe::MINUTE_5, 10);
    let first = gateway.bars(&stream).unwrap();
    assert_eq!(gateway.bars(&stream).unwrap().len(), first.len());
    let activity = gateway.activity();
    assert_eq!(
        (activity.live, activity.active_live, activity.refused),
        (1, 1, 0)
    );
}

/// The frame that closes a page tells where its window starts. In 1970 that is a number of eight
/// digits, which the connection takes for a calendar date. The bars came before it and are whole.
#[test]
fn a_page_whose_window_starts_in_1970_keeps_all_its_bars() {
    use local_charts_market_core::calendar::days_from_civil;
    let (fake, gateway) = rig();
    fake.options().around_the_clock = true;
    let page = BarsRequest {
        before_ms: Some(days_from_civil(1974, 5, 10) * 86_400_000),
        ..newest("QAAD", Timeframe::DAY_1, 1_000)
    };
    let bars = gateway.bars(&page).unwrap();
    let sent = fake.requests_of("sent-bars");
    assert_eq!(bars.len(), 1_000);
    // The window starts a few sessions before the first day asked for, still in 1970.
    let more = sent[0].detail.parse::<i64>().unwrap() - 1_000;
    let first = start_ms(&bars[0]) / 1_000;
    let start = first - more * 2 * 86_400;
    assert!(start >= 10_000_000 && first < 100_000_000, "{start}");
    assert_ascending(&bars);
}

/// Only the queue decides what is sent: a page under way when the connection is lost is not sent
/// again on the next one by the client library.
#[test]
fn a_page_lost_with_its_connection_is_not_sent_again_behind_the_queue() {
    let (fake, gateway) = rig();
    fake.options().silent_history = true;
    std::thread::scope(|scope| {
        let page = scope.spawn(|| {
            gateway.bars(&BarsRequest {
                before_ms: Some(MIDSESSION * 1_000 - 86_400_000),
                ..newest("AAPL", Timeframe::MINUTE_5, 10)
            })
        });
        fake.wait_for("historical", 1);
        fake.disconnect_all();
        let error = page.join().unwrap().unwrap_err();
        assert!(!error.is_for_its_length(), "{error:?}");
    });
    // The call is over, and with it whatever would have sent the page again.
    assert_eq!(fake.requests_of("historical").len(), 1);
}

/// More charts than were kept while pages had eight requests to themselves.
#[test]
fn thirty_four_charts_keep_their_streams_and_leave_room_for_pages() {
    const NAMES: [&str; 16] = [
        "QAAA", "QAAB", "QAAC", "QAAD", "QAAE", "QAAF", "QAAG", "QAAH", "QAAI", "QAAJ", "QAAK",
        "QAAL", "QAAM", "QAAN", "QAAO", "QAAP",
    ];
    let (fake, gateway) = rig();
    fake.options().around_the_clock = true;
    let lengths = [
        Timeframe::MINUTE_1,
        Timeframe::MINUTE_5,
        Timeframe::MINUTE_15,
    ];
    for _ in 0..3 {
        let charts = lengths
            .into_iter()
            .flat_map(|l| NAMES.map(|name| (name, l)));
        for (name, length) in charts.take(34) {
            gateway.bars(&newest(name, length, 10)).unwrap();
        }
    }
    assert_eq!(gateway.activity().live, 34);
    let page = BarsRequest {
        before_ms: Some(MIDSESSION * 1_000 - 86_400_000),
        ..newest("QAAA", Timeframe::MINUTE_5, 10)
    };
    assert!(gateway.bars(&page).unwrap().len() >= 10);
}

/// Ten charts of one stock's days and their studies cost what the longest of them does.
#[test]
fn a_charts_older_days_and_its_studies_share_one_read() {
    use local_charts_market_core::market::session;
    let (fake, mut gateway) = rig();
    fake.options().around_the_clock = true;
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    let now = MIDSESSION * 1_000;
    let page = |before_ms, count| {
        let bars = gateway
            .bars(&BarsRequest {
                before_ms: Some(before_ms),
                ..newest("QAAA", Timeframe::DAY_1, count)
            })
            .unwrap();
        assert_eq!(bars.len(), count);
        assert!(start_ms(&bars[count - 1]) < before_ms);
        bars
    };
    let study = page(now + 1, 6_000);
    let oldest = start_ms(&study[6_000 - 500]);
    assert_eq!(page(oldest, 5_000), study[500..5_500]);
    assert_eq!(page(now + 1, 200), study[5_800..]);
    let sent = fake.requests_of("historical");
    assert_eq!(sent.len(), 1);
    // With an end, even one of this moment, a real Gateway takes up to 17 seconds for these days.
    assert!(sent[0].detail.contains("end=\"\""), "{}", sent[0].detail);
    // A replay cut inside a session reads its own day, up to there.
    let cut = session::open_ms(DAY - 1) + 3_600_000;
    let replayed = page(cut, 200);
    assert_eq!(fake.requests_of("historical").len(), 2);
    assert_eq!(start_ms(&replayed[199]), (DAY - 1) * 86_400_000);
    assert_ne!(replayed[199], study[6_000 - 2]);
    assert_eq!(replayed[..199], study[6_000 - 201..6_000 - 2]);
}

#[test]
fn a_refusal_stops_what_is_queued_and_history_starts_again_slowly_after_it() {
    let (fake, gateway) = rig();
    let gateway = std::sync::Arc::new(gateway);
    fake.options().refuse_next = 1;
    let names = [
        "AAPL", "MSFT", "SPY", "QAAA", "QAAB", "QAAC", "QAAD", "QAAE",
    ];
    let ends: Vec<_> = names
        .into_iter()
        .map(|name| {
            let gateway = gateway.clone();
            std::thread::spawn(move || gateway.bars(&newest(name, Timeframe::MINUTE_5, 10)))
        })
        .collect();
    let refused = ends
        .into_iter()
        .map(|end| end.join().unwrap())
        .filter(Result::is_err)
        .count();
    assert!(refused >= 1);
    let sent = fake.requests_of("historical").len();
    // Charts keep asking. None of it reaches the program.
    for _ in 0..50 {
        for name in names {
            let _ = gateway.bars(&BarsRequest {
                before_ms: Some(MIDSESSION * 1_000),
                ..newest(name, Timeframe::MINUTE_5, 10)
            });
        }
    }
    assert_eq!(fake.requests_of("historical").len(), sent);
    assert_eq!(gateway.activity().refused, 1);
    assert_eq!(gateway.activity().backed_off as usize, 400 + refused - 1);
}

#[test]
fn closed_market_option_chart_uses_snapshot_caches_and_caps_duration() {
    let (fake, mut gateway) = rig();
    fake.set_now(AFTER_CLOSE);
    gateway.patience.now_ms = || AFTER_CLOSE * 1_000;
    let occ = "AAPL270104C00332500";
    let req = newest(occ, Timeframe::MINUTE_30, 1_500);

    // 1. Closed regular session requests a plain snapshot (keep=false) with capped duration (60 D, never 365 D).
    let bars = gateway.bars(&req).expect("closed option bars");
    assert!(!bars.is_empty());
    assert_ascending(&bars);
    let sent = fake.requests_of("historical");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].detail.contains("keep=false"), "{}", sent[0].detail);
    assert!(sent[0].detail.contains("60 D"), "{}", sent[0].detail);

    // 2. Subsequent poll while market remains closed serves from cache without hitting IBKR again.
    let again = gateway.bars(&req).expect("cached closed option bars");
    assert_eq!(again.len(), bars.len());
    assert_eq!(fake.requests_of("historical").len(), 1);

    // 3. Once the market opens, the snapshot-only entry upgrades to a live stream.
    fake.set_now(MIDSESSION);
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    let open_bars = gateway.bars(&req).expect("open option bars");
    assert!(!open_bars.is_empty());
    let sent_after = fake.requests_of("historical");
    assert_eq!(sent_after.len(), 2, "{sent_after:?}");
    assert!(
        sent_after[1].detail.contains("keep=true"),
        "{}",
        sent_after[1].detail
    );
}

#[test]
fn failed_closed_to_open_option_upgrade_backs_off_until_quiet_elapses() {
    let (fake, mut gateway) = rig();
    fake.set_now(AFTER_CLOSE);
    gateway.patience.now_ms = || AFTER_CLOSE * 1_000;
    let occ = "AAPL270104C00332500";
    let req = newest(occ, Timeframe::MINUTE_30, 100);

    // Closed-market snapshot populates cache.
    let closed_bars = gateway.bars(&req).expect("closed snapshot");
    assert!(!closed_bars.is_empty());
    assert_eq!(fake.requests_of("historical").len(), 1);

    // Market opens, first upgrade attempt is refused -> falls back to cached snapshot and
    // records open-session `tried_ms` so immediate subsequent polls back off instead of looping.
    fake.set_now(MIDSESSION);
    gateway.patience.now_ms = || MIDSESSION * 1_000;
    fake.options().refuse_next = 1;
    let after_fail = gateway.bars(&req).expect("reuses cached snapshot on refusal");
    assert_eq!(after_fail.len(), closed_bars.len());
    let attempts_after_fail = fake.requests_of("historical").len();
    assert_eq!(attempts_after_fail, 2);

    // Immediate polls must reuse cached bars without hammering IBKR while quiet has not elapsed.
    for _ in 0..5 {
        let reused = gateway.bars(&req).expect("backoff reuse");
        assert_eq!(reused.len(), closed_bars.len());
    }
    assert_eq!(fake.requests_of("historical").len(), attempts_after_fail);
}
