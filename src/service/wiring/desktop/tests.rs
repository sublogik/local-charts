//! The client against the stand-in program (`fake.rs`), over HTTPS on 127.0.0.1: what charts,
//! pickers and watchlists get, and that no limit is passed.

use super::fake::{Behaviour, FakeDesktop, Identity, Row, quick};
use super::queue::Limits;
use super::*;
use crate::service::notify::counting::counter;
use local_charts_market::ports::gateway::{
    BarFeed, DesktopFault, MarketDataKind, PriceBasis, Stamp,
};
use local_charts_market_core::DataSource;
use local_charts_market_core::calendar::days_from_civil;
use local_charts_market_core::market::ibkr_listing::Kind;
use local_charts_market_core::market::option::{self, Right};
use local_charts_market_core::market::session;
use serde_json::json;
use std::sync::atomic::{AtomicI64, Ordering};

const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;
/// Wednesday 2026-12-16 10:31:30 in New York: an hour into a session.
const MIDSESSION: i64 = 1_797_435_090_000;
/// The same day, 16:30.
const AFTER_CLOSE: i64 = 1_797_456_600_000;

fn clock(at: i64) -> Arc<AtomicI64> {
    Arc::new(AtomicI64::new(at))
}

fn rig(at: i64) -> (Arc<AtomicI64>, FakeDesktop, DesktopGateway) {
    let now = clock(at);
    let fake = FakeDesktop::start(Arc::clone(&now));
    let gateway = fake.gateway();
    (now, fake, gateway)
}

fn ask(ticker: &str, length: Timeframe, feed: BarFeed, count: usize) -> BarsRequest<'_> {
    BarsRequest {
        feed,
        ticker,
        length,
        before_ms: None,
        count,
    }
}

fn minutes(ticker: &str, count: usize) -> BarsRequest<'_> {
    ask(ticker, Timeframe::MINUTE_1, BarFeed::Regular, count)
}

/// What the program has, as this app should give it: to a cent's thousandth and a whole share.
fn told(bar: &Bar) -> (Stamp, [i64; 4], Option<i64>) {
    let prices = [bar.open, bar.high, bar.low, bar.close];
    (
        bar.stamp,
        prices.map(|price| (price * 1e5).round() as i64),
        bar.volume.map(|volume| volume.round() as i64),
    )
}

fn expected(row: &Row, day: bool) -> (Stamp, [i64; 4], Option<i64>) {
    told(&Bar {
        stamp: if day {
            Stamp::Day(session::local_day(row.at))
        } else {
            Stamp::Instant(row.at)
        },
        open: row.open,
        high: row.high,
        low: row.low,
        close: row.close,
        volume: Some(row.volume),
    })
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn candles_of_every_length_and_session_have_the_programs_times_prices_and_volumes() {
    use BarFeed::{Extended, Overnight, Regular};
    let lengths = [
        (Timeframe::MINUTE_1, 900),
        (Timeframe::MINUTE_5, 500),
        (Timeframe::MINUTE_15, 300),
        (Timeframe::MINUTE_30, 250),
        (Timeframe::DAY_1, 400),
    ];
    // At night, an hour into it, and an hour into the regular session.
    for (at, feeds) in [
        (MIDSESSION, &[Regular, Extended][..]),
        (
            AFTER_CLOSE + 5 * 60 * MINUTE,
            &[Regular, Extended, Overnight],
        ),
    ] {
        let (_, fake, gateway) = rig(at);
        for (length, count) in lengths {
            let day = length == Timeframe::DAY_1;
            for feed in feeds
                .iter()
                .copied()
                .filter(|feed| !day || *feed != Overnight)
            {
                let bars = gateway.bars(&ask("AAPL", length, feed, count)).unwrap();
                let name = format!("{} {feed:?} at {at}", length.label());
                let span = if day { 1_100 } else { 60 } * DAY;
                let truth = fake.candles("AAPL", feed, length.nominal_ms(), (at - span, at));
                // A night is short, and reaches back as many dates as the days do.
                let least = if feed == Overnight { 5 } else { count };
                assert!(bars.len() >= least, "{name}: {}", bars.len());
                let truth = &truth[truth.len() - bars.len()..];
                for (bar, row) in bars.iter().zip(truth) {
                    // The evening's half hours belong to the next date.
                    if day && feed == Extended {
                        assert_eq!(told(bar).1, expected(row, true).1, "{name}");
                    } else {
                        assert_eq!(told(bar), expected(row, day), "{name}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_candle_says_the_moment_ibkr_documents_and_other_markets_keep_their_own_hours() {
    let (_, _fake, gateway) = rig(MIDSESSION);
    let days = gateway
        .bars(&ask("AAPL", Timeframe::DAY_1, BarFeed::Regular, 5))
        .unwrap();
    let today = days_from_civil(2026, 12, 16);
    assert_eq!(days.last().unwrap().stamp, Stamp::Day(today));
    let bars = gateway.bars(&minutes("AAPL", 5)).unwrap();
    // 10:31 in New York.
    let forming = today * DAY + (15 * 60 + 31) * MINUTE;
    assert_eq!(bars.last().unwrap().stamp, Stamp::Instant(forming));
    for (ticker, volume) in [
        ("ESH7@CME.USD.FUT.495512563", true),
        ("EUR.USD@IDEALPRO.USD.CASH.12087792", false),
        ("BTC@PAXOS.USD.CRYPTO.479624278", true),
        ("SPX@CBOE.USD.IND.416904", false),
        ("7203@TSEJ.JPY.14016545", true),
        ("AAPL270115C00200000", true),
    ] {
        let name = option::parse(ticker).map_or(1_200, |_| 300);
        let bars = gateway
            .bars(&ask(ticker, Timeframe::MINUTE_1, BarFeed::Extended, name))
            .unwrap_or_else(|error| panic!("{ticker}: {error:?}"));
        assert!(bars.len() >= name, "{ticker}: {}", bars.len());
        assert_eq!(
            bars.iter().all(|bar| bar.volume.is_some()),
            volume,
            "{ticker}"
        );
        let grid = DataSource::Ibkr.market_grid(ticker);
        let opened: Vec<i64> = bars
            .iter()
            .map(|bar| bar.stamp.open_ms(grid).unwrap())
            .collect();
        assert!(opened.is_sorted_by(|a, b| a < b), "{ticker}");
        assert!(
            opened
                .iter()
                .all(|at| super::super::gateway::is_trading_now(ticker, BarFeed::Extended, *at))
        );
    }
}

fn opened(bar: &Bar) -> i64 {
    match bar.stamp {
        Stamp::Instant(at) => at,
        Stamp::Day(day) => day * DAY,
    }
}

/// Reads back from now in pages, as a chart scrolled to the left does.
fn scrolled(gateway: &DesktopGateway, first: BarsRequest<'_>, pages: usize) -> Vec<Bar> {
    let mut all = gateway.bars(&first).unwrap();
    for _ in 1..pages {
        let before = opened(&all[0]);
        let mut older = gateway
            .bars(&BarsRequest {
                before_ms: Some(before),
                ..first
            })
            .unwrap();
        assert!(older.iter().all(|bar| opened(bar) < before));
        older.append(&mut all);
        all = older;
    }
    all
}

#[test]
fn older_candles_join_without_a_gap_or_a_repeat_over_weekends_and_long_closures() {
    for (length, count, pages) in [
        (Timeframe::MINUTE_1, 1_000, 5),
        (Timeframe::MINUTE_5, 700, 4),
        (Timeframe::MINUTE_30, 300, 3),
    ] {
        let (_, fake, gateway) = rig(MIDSESSION);
        // Two weeks nothing traded: longer than a page of minutes reaches.
        let from = days_from_civil(2026, 11, 30);
        fake.set(|fake| fake.closed_days.extend(from..from + 12));
        let bars = scrolled(
            &gateway,
            ask("AAPL", length, BarFeed::Regular, count),
            pages,
        );
        assert!(bars.len() >= count * pages);
        let first = opened(&bars[0]);
        let truth = fake.candles(
            "AAPL",
            BarFeed::Regular,
            length.nominal_ms(),
            (first, MIDSESSION),
        );
        assert!(first < from * DAY, "it reached over the closure");
        assert_eq!(
            bars.iter().map(told).collect::<Vec<_>>(),
            truth
                .iter()
                .map(|row| expected(row, false))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_page_is_short_only_where_the_history_begins() {
    let (_, fake, gateway) = rig(MIDSESSION);
    let listed = MIDSESSION - 6 * DAY;
    fake.set(|fake| fake.listed = listed);
    let bars = gateway.bars(&minutes("AAPL", 5_000)).unwrap();
    let truth = fake.candles("AAPL", BarFeed::Regular, MINUTE, (listed, MIDSESSION));
    assert_eq!(bars.len(), truth.len());
    // A failure on the way is not a beginning.
    let (_, fake, gateway) = rig(MIDSESSION);
    gateway.bars(&minutes("AAPL", 300)).unwrap();
    fake.set(|fake| {
        fake.always
            .push(("/history", 500, json!({"error":"something broke"})));
    });
    let older = BarsRequest {
        before_ms: Some(MIDSESSION - DAY),
        ..minutes("AAPL", 2_000)
    };
    assert!(matches!(
        gateway.bars(&older),
        Err(Error::Refused { code: 500, .. })
    ));
}

/// Every candle the program has in the newest `count` before `before`, and no other.
fn reads_all_before(
    fake: &FakeDesktop,
    gateway: &DesktopGateway,
    request: BarsRequest<'_>,
    before: i64,
) {
    let bars = gateway
        .bars(&BarsRequest {
            before_ms: Some(before),
            ..request
        })
        .unwrap();
    let length = request.length.nominal_ms();
    let span = (before - 120 * DAY, before);
    let truth = fake.candles(request.ticker, request.feed, length, span);
    let wanted = request.count.min(truth.len());
    let name = format!("{} {}", request.ticker, request.length.label());
    assert!(bars.len() >= wanted, "{name}: {} of {wanted}", bars.len());
    let truth = &truth[truth.len() - bars.len()..];
    for (bar, row) in bars.iter().zip(truth) {
        assert_eq!(told(bar), expected(row, false), "{name}");
    }
}

const HOUR: i64 = 60 * MINUTE;

/// An hour of the day so many days before the 16th, in New York's winter.
fn ago(days: i64, hour: i64, minute: i64) -> i64 {
    (days_from_civil(2026, 12, 16) - days) * DAY + (hour + 5) * HOUR + minute * MINUTE
}

#[test]
fn hours_the_app_does_not_know_never_decide_which_candles_are_asked_for() {
    let sydney = "BHP@ASX.AUD.4036812";
    // Monday the 21st, 13:00 in Sydney; its first hour was Sunday's last in UTC.
    let midnight = days_from_civil(2026, 12, 21) * DAY;
    let (_, fake, gateway) = rig(midnight + 2 * HOUR);
    let request = minutes(sydney, 60);
    reads_all_before(&fake, &gateway, request, midnight - 30 * MINUTE);
    let request = minutes(sydney, 900);
    reads_all_before(&fake, &gateway, request, midnight - 30 * MINUTE);
    // A day before this begins within a candle of that hour, which is read again whole.
    let now = midnight + DAY - 28 * MINUTE + 30_000;
    let (_, fake, gateway) = rig(now);
    let five = ask(sydney, Timeframe::MINUTE_5, BarFeed::Regular, 5);
    let bars = gateway.bars(&five).unwrap();
    let truth = fake.candles(sydney, BarFeed::Regular, 5 * MINUTE, (now - 9 * DAY, now));
    let truth = &truth[truth.len() - bars.len()..];
    assert_eq!(told(&bars[0]), expected(&truth[0], false));
}

#[test]
fn an_option_few_trade_keeps_every_candle_however_long_nobody_traded_it() {
    let option = "AAPL270115C00200000";
    for (length, count, only) in [
        // Nothing on Wednesday the 9th, and trades in the week before it.
        (
            Timeframe::MINUTE_30,
            10,
            vec![
                (ago(13, 13, 0), ago(13, 15, 0)),
                (ago(9, 10, 0), ago(9, 12, 0)),
                (ago(8, 10, 0), ago(8, 11, 0)),
            ],
        ),
        (
            Timeframe::MINUTE_5,
            12,
            vec![(ago(16, 10, 0), ago(16, 11, 0))],
        ),
        (
            Timeframe::MINUTE_1,
            90,
            vec![
                (ago(70, 10, 0), ago(70, 11, 0)),
                (ago(26, 12, 0), ago(26, 12, 30)),
            ],
        ),
    ] {
        let (_, fake, gateway) = rig(MIDSESSION);
        fake.set(|fake| fake.only = Some(only));
        let request = ask(option, length, BarFeed::Regular, count);
        reads_all_before(&fake, &gateway, request, ago(6, 10, 0));
        // More than there are: it ends, and soon.
        let asked = fake.asked_of("/history").len();
        reads_all_before(
            &fake,
            &gateway,
            BarsRequest {
                count: 500,
                ..request
            },
            ago(6, 10, 0),
        );
        assert!(fake.asked_of("/history").len() - asked < 15);
    }
}

#[test]
fn a_session_longer_than_a_page_is_read_back_to_its_opening() {
    for refuses in [vec![], vec!["16h"]] {
        let (_, fake, gateway) = rig(MIDSESSION);
        fake.set(|fake| {
            fake.refuses = refuses;
            fake.only = Some(vec![
                (ago(5, 11, 0), ago(5, 11, 30)),
                (ago(2, 18, 30), ago(2, 19, 0)),
                (ago(1, 14, 0), ago(1, 14, 30)),
            ]);
        });
        let future = "ESH7@CME.USD.FUT.495512563";
        for count in [30, 60, 200] {
            let request = ask(future, Timeframe::MINUTE_1, BarFeed::Extended, count);
            reads_all_before(&fake, &gateway, request, ago(1, 14, 0));
        }
    }
}

#[test]
fn minutes_kept_for_fewer_years_than_days_end_where_they_do() {
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake| fake.minutes_since = ago(3, 0, 0));
    let bars = gateway.bars(&minutes("AAPL", 5_000)).unwrap();
    assert_eq!(opened(&bars[0]), ago(2, 9, 30));
    assert!(fake.asked_of("/history").len() < 12);
}

#[test]
fn a_day_of_all_hours_keeps_its_last_hour_at_the_end_of_a_page() {
    let (_, fake, gateway) = rig(MIDSESSION);
    let request = ask("AAPL", Timeframe::DAY_1, BarFeed::Extended, 4);
    let bars = scrolled(&gateway, request, 5);
    let span = (MIDSESSION - 90 * DAY, MIDSESSION);
    let truth = fake.candles("AAPL", BarFeed::Extended, DAY, span);
    let truth = &truth[truth.len() - bars.len()..];
    assert!(bars.len() >= 20);
    for (bar, row) in bars.iter().zip(truth) {
        let (is, should) = (told(bar), expected(row, true));
        assert_eq!((is.1, is.2), (should.1, should.2), "{:?}", bar.stamp);
    }
}

#[test]
fn an_answer_cut_at_its_newest_end_is_asked_shorter() {
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake| fake.keeps_oldest = true);
    let request = ask("AAPL", Timeframe::MINUTE_1, BarFeed::Extended, 1_500);
    let bars = scrolled(&gateway, request, 3);
    let span = (MIDSESSION - 20 * DAY, MIDSESSION);
    let truth = fake.candles("AAPL", BarFeed::Extended, MINUTE, span);
    let truth = &truth[truth.len() - bars.len()..];
    assert!(bars.len() >= 4_500);
    for (bar, row) in bars.iter().zip(truth) {
        assert_eq!(told(bar), expected(row, false));
    }
}

#[test]
fn a_period_ibkr_does_not_serve_in_the_asked_bars_is_asked_shorter_from_then_on() {
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake| fake.widens = true);
    let request = ask("AAPL", Timeframe::MINUTE_5, BarFeed::Regular, 300);
    let bars = gateway.bars(&request).unwrap();
    let truth = fake.candles(
        "AAPL",
        BarFeed::Regular,
        5 * MINUTE,
        (MIDSESSION - 20 * DAY, MIDSESSION),
    );
    let truth = &truth[truth.len() - bars.len()..];
    assert!(bars.len() >= 300);
    assert_eq!(told(&bars[0]), expected(&truth[0], false));
    let periods = |fake: &FakeDesktop| -> Vec<String> {
        let asked = fake.asked_of("/history");
        asked
            .iter()
            .map(|asked| asked.query["period"].clone())
            .collect()
    };
    let wide = periods(&fake)
        .iter()
        .filter(|period| *period == "1w")
        .count();
    assert_eq!(wide, 1);
    gateway
        .bars(&ask("SPY", Timeframe::MINUTE_5, BarFeed::Regular, 300))
        .unwrap();
    let wide = periods(&fake)
        .iter()
        .filter(|period| *period == "1w")
        .count();
    assert_eq!(wide, 1, "remembered");
}

#[test]
fn a_closed_candle_never_changes_while_the_forming_one_follows_the_program() {
    let start = MIDSESSION - 30_000;
    let (now, fake, gateway) = rig(start);
    let gateway = Arc::new(gateway);
    let mut closed: std::collections::HashMap<i64, _> = std::collections::HashMap::new();
    let mut last = Vec::new();
    let (notify, _) = counter();
    gateway.bars(&minutes("AAPL", 60)).unwrap();
    // Six minutes, five seconds at a time.
    for step in 0..72 {
        let at = start + step * 5_000;
        now.store(at, Ordering::Release);
        gateway.live_feed("AAPL", 1, || notify.clone());
        std::thread::sleep(Duration::from_millis(30));
        let bars = gateway.bars(&minutes("AAPL", 60)).unwrap();
        for bar in &bars {
            let opened = opened(bar);
            // Read again two seconds after its end, and settled then.
            if opened + MINUTE + 2_000 <= at {
                let held = closed.entry(opened).or_insert_with(|| told(bar));
                assert_eq!(*held, told(bar), "a closed candle changed");
            }
        }
        last = bars;
    }
    let end = now.load(Ordering::Acquire);
    let truth = fake.candles("AAPL", BarFeed::Regular, MINUTE, (end - 60 * MINUTE, end));
    for row in truth.iter().rev().skip(1).take(20) {
        assert_eq!(
            closed.get(&row.at),
            Some(&expected(row, false)),
            "every candle, whole"
        );
    }
    assert!(last.len() >= 65, "new candles came");
}

#[test]
fn the_price_on_screen_moves_the_forming_candle_and_wakes_the_chart() {
    let (now, fake, gateway) = rig(MIDSESSION);
    let gateway = Arc::new(gateway);
    let (notify, told) = counter();
    let ask = |reader| gateway.live_feed("AAPL", reader, || notify.clone());
    // A price is never what connects.
    assert_eq!(ask(1), LiveFeed::default());
    assert!(fake.asked().is_empty());
    let before = gateway.bars(&minutes("AAPL", 30)).unwrap();
    ask(1);
    wait_for("the first figures", || {
        ask(2);
        fake.asked_of("/snapshot").len() > 4
    });
    assert_eq!(ask(1).price, None, "the last there was is not news");
    now.fetch_add(10_000, Ordering::AcqRel);
    wait_for("a price", || ask(1).price.is_some());
    let live = ask(1).price.unwrap();
    assert_eq!(live.at_ms, MIDSESSION + 10_000);
    assert!(told.load(Ordering::SeqCst) >= 1);
    let after = gateway.bars(&minutes("AAPL", 30)).unwrap();
    assert_eq!(after.len(), before.len());
    assert!((after.last().unwrap().close - live.price).abs() < 1e-3);
    assert_eq!(after[..29], before[..29]);
    // A price of the next minute begins no candle.
    now.store(MIDSESSION + 31_000, Ordering::Release);
    wait_for("the next price", || {
        ask(1)
            .price
            .is_some_and(|live| live.at_ms > MIDSESSION + 30_000)
    });
    let next = gateway.bars(&minutes("AAPL", 30)).unwrap();
    assert_eq!(next.last().unwrap().stamp, before.last().unwrap().stamp);
    // Delayed prices are said to be, and draw nothing.
    fake.set(|fake| fake.availability = 'D');
    wait_for("the delay", || ask(1).delayed);
    assert_eq!(ask(1).price, None);
}

/// Ten charts and their prices on a clock that runs a minute in under a second, with IBKR's limits
/// made as much shorter: far more is wanted than may be asked.
#[test]
fn ten_charts_never_pass_a_limit_and_their_prices_go_on() {
    let (now, fake, _) = rig(MIDSESSION);
    let window = Duration::from_secs(3);
    let limits = Limits {
        gap: Duration::from_millis(12),
        window,
        history: 40,
        history_low: 25,
        live_gap: Duration::from_millis(100),
        ..quick()
    };
    let gateway = Arc::new(fake.gateway_with(limits, &fake.token(), &fake.identity));
    gateway.focus("A7");
    let until = Instant::now() + Duration::from_secs(8);
    std::thread::scope(|scope| {
        for chart in 0..10 {
            let gateway = Arc::clone(&gateway);
            scope.spawn(move || {
                let ticker = format!("A{chart}");
                let (notify, _) = counter();
                while Instant::now() < until {
                    let bars = gateway.bars(&minutes(&ticker, 300)).unwrap();
                    assert!(bars.len() >= 300);
                    gateway.live_feed(&ticker, chart, || notify.clone());
                    // Scrolling and studies want older ones meanwhile.
                    let older = BarsRequest {
                        before_ms: Some(MIDSESSION - (1 + bars.len() as i64 % 7) * DAY),
                        ..minutes(&ticker, 300)
                    };
                    gateway.bars(&older).unwrap();
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
        }
        scope.spawn(|| {
            while Instant::now() < until {
                now.fetch_add(5_000, Ordering::AcqRel);
                std::thread::sleep(Duration::from_millis(60));
            }
        });
    });
    let history = fake.asked_of("/history");
    assert!(
        history.len() > 60,
        "the allowance is used: {}",
        history.len()
    );
    for (index, first) in history.iter().enumerate() {
        // An answer that took a moment brings two arrivals closer than they were sent.
        let within = window - Duration::from_millis(150);
        let count = history[index..]
            .iter()
            .take_while(|asked| asked.at.duration_since(first.at) < within)
            .count();
        assert!(count <= 40, "{count} in a window");
    }
    let prices = fake.asked_of("/snapshot");
    assert!(prices.len() >= 40, "history does not hold the prices");
    let most = prices
        .iter()
        .map(|asked| asked.query["conids"].split(',').count());
    assert_eq!(most.max(), Some(10), "one question for all charts");
}

#[test]
fn ten_quiet_charts_cost_one_price_question_at_a_time_and_seldom_a_read() {
    let (_, fake, gateway) = rig(MIDSESSION);
    let gateway = Arc::new(gateway);
    let (notify, _) = counter();
    let charts: Vec<String> = (0..10).map(|chart| format!("A{chart}")).collect();
    for ticker in &charts {
        gateway.bars(&minutes(ticker, 300)).unwrap();
    }
    let read = fake.asked_of("/history").len();
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(2) {
        for ticker in &charts {
            gateway.bars(&minutes(ticker, 300)).unwrap();
            gateway.live_feed(ticker, 1, || notify.clone());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(fake.asked_of("/history").len(), read);
    assert_eq!(gateway.kept.len(), 10);
    // Forty milliseconds apart here.
    assert!(fake.asked_of("/snapshot").len() <= 55);
}

#[test]
fn a_refusal_for_pace_stops_everything_and_one_question_tries_again() {
    let (_, fake, gateway) = rig(MIDSESSION);
    gateway.bars(&minutes("AAPL", 60)).unwrap();
    let too_many = |error: Error| matches!(error, Error::Refused { code: 100, .. });
    fake.set(|fake| {
        fake.next
            .push_back(("/history", 429, json!({"error":"Too many requests"})));
    });
    assert!(too_many(gateway.bars(&minutes("SPY", 60)).unwrap_err()));
    let sent = fake.asked().len();
    let paused = Instant::now();
    while paused.elapsed() < Duration::from_millis(250) {
        assert!(too_many(gateway.bars(&minutes("SPY", 60)).unwrap_err()));
        // What is held is still shown.
        assert!(gateway.bars(&minutes("AAPL", 60)).is_ok());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fake.asked().len(), sent, "nothing is sent meanwhile");
    assert!(gateway.usage().paused_seconds <= 1);
    wait_for("it goes on", || gateway.bars(&minutes("SPY", 60)).is_ok());
    assert!(gateway.usage().backed_off >= 1);
}

#[test]
fn a_wrong_token_is_said_and_not_sent_again_until_it_is_tested() {
    let (_, fake, _) = rig(MIDSESSION);
    let wrong = "x".repeat(43);
    let gateway = fake.gateway_with(quick(), &wrong, &fake.identity);
    let refused = Err(Error::Desktop(DesktopFault::Token));
    assert_eq!(gateway.check(), refused);
    let sent = fake.asked().len();
    std::thread::sleep(Duration::from_millis(120));
    let error = gateway.bars(&minutes("AAPL", 60)).unwrap_err();
    assert_eq!(gateway.check(), refused);
    assert_eq!(fake.asked().len(), sent);
    assert!(!format!("{error:?}").contains(&wrong));
    assert_eq!(gateway.test(), refused);
    assert!(fake.asked().len() > sent);
    // Signed out is another thing: IBKR says that, not the program.
    let (_, fake, gateway) = rig(MIDSESSION);
    gateway.check().unwrap();
    fake.set(|fake| {
        fake.authenticated = false;
        fake.opens = false;
    });
    assert_eq!(gateway.bars(&minutes("AAPL", 60)), Err(Error::Disconnected));
}

#[test]
fn only_the_saved_certificate_is_trusted_and_no_other_gets_the_token() {
    let (_, fake, gateway) = rig(MIDSESSION);
    assert_eq!(gateway.check(), Ok(()), "one of the same shape is accepted");
    let sent = fake.asked().len();
    let other = Identity::new();
    let gateway = fake.gateway_with(quick(), &fake.token(), &other);
    assert_eq!(
        gateway.check(),
        Err(Error::Desktop(DesktopFault::Certificate))
    );
    assert_eq!(fake.asked().len(), sent, "nothing was sent to it");
}

#[test]
fn a_saved_certificate_is_trusted_whether_or_not_it_is_marked_as_an_authority() {
    let now = clock(MIDSESSION);
    let fake = FakeDesktop::start_as(now, 0, Arc::new(Identity::authority()));
    assert_eq!(fake.gateway().check(), Ok(()));
    let sent = fake.asked().len();
    let other = fake.gateway_with(quick(), &fake.token(), &Identity::authority());
    assert_eq!(
        other.check(),
        Err(Error::Desktop(DesktopFault::Certificate))
    );
    assert_eq!(fake.asked().len(), sent, "nothing was sent to it");
}

#[test]
fn closing_the_lines_of_a_program_no_longer_asked_opens_no_session() {
    let (_, fake, gateway) = rig(MIDSESSION);
    gateway.prices(&["AAPL"]).unwrap();
    assert_eq!(gateway.queue.open_lines(), 1);
    // Trader Workstation has the session now, and this program says only that it has none.
    fake.set(|fake| fake.authenticated = false);
    gateway.forget();
    wait_for("nothing is left to close", || {
        gateway.queue.open_lines() == 0
    });
    // The line is taken off the list before the program is asked about it.
    std::thread::sleep(Duration::from_millis(300));
    assert!(fake.asked_of("/ssodh/init").is_empty());
}

#[test]
fn the_session_is_opened_once_and_never_taken() {
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake| fake.authenticated = false);
    assert_eq!(gateway.check(), Ok(()));
    let opened = fake.asked_of("/ssodh/init");
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].body, r#"{"publish":true,"compete":false}"#);
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake| {
        fake.authenticated = false;
        fake.competing = true;
    });
    assert_eq!(gateway.check(), Err(Error::Disconnected));
    assert!(fake.asked_of("/ssodh/init").is_empty());
}

#[test]
fn a_session_that_ends_is_asked_for_again_after_a_while_or_when_tested() {
    let (_, fake, _) = rig(MIDSESSION);
    let limits = |again| Limits {
        session_again: again,
        ..quick()
    };
    let opened = |fake: &FakeDesktop| fake.asked_of("/ssodh/init").len();
    let again = Duration::from_millis(400);
    let gateway = fake.gateway_with(limits(again), &fake.token(), &fake.identity);
    fake.set(|fake| fake.authenticated = false);
    gateway.check().unwrap();
    // IBKR's break at night: at first the session cannot be opened.
    fake.set(|fake| {
        fake.authenticated = false;
        fake.opens = false;
    });
    wait_for("it is asked for again", || {
        assert_eq!(gateway.bars(&minutes("AAPL", 60)), Err(Error::Disconnected));
        opened(&fake) == 2
    });
    fake.set(|fake| fake.opens = true);
    wait_for("the charts go on", || {
        gateway.bars(&minutes("AAPL", 60)).is_ok()
    });
    assert_eq!(opened(&fake), 3, "not with every look");
    let bodies = fake.asked_of("/ssodh/init");
    assert!(
        bodies
            .iter()
            .all(|asked| asked.body.contains("\"compete\":false"))
    );
    // The person's own test does not wait for that.
    let hour = Duration::from_secs(3_600);
    let gateway = fake.gateway_with(limits(hour), &fake.token(), &fake.identity);
    for tests in 1..3 {
        fake.set(|fake| fake.authenticated = false);
        gateway.test().unwrap();
        assert_eq!(opened(&fake), 3 + tests);
    }
}

#[test]
fn a_program_without_the_prefix_in_its_paths_is_understood() {
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake| fake.bare = true);
    assert!(gateway.bars(&minutes("AAPL", 60)).is_ok());
    let paths = fake.asked();
    let long = paths
        .iter()
        .filter(|asked| asked.path.starts_with("/v1/api"));
    assert_eq!(long.count(), 1);
}

#[test]
fn a_program_closed_and_opened_again_brings_the_candles_it_missed() {
    let (now, fake, gateway) = rig(MIDSESSION);
    gateway.bars(&minutes("AAPL", 120)).unwrap();
    let (port, identity) = (fake.port(), Arc::clone(&fake.identity));
    drop(fake);
    now.fetch_add(20 * MINUTE, Ordering::AcqRel);
    let gone = Err(Error::NotRunning(format!("127.0.0.1:{port}")));
    assert_eq!(gateway.bars(&minutes("AAPL", 120)), gone);
    assert!(!gateway.is_up());
    let fake = FakeDesktop::start_as(Arc::clone(&now), port, identity);
    wait_for("it is found again", || gateway.check().is_ok());
    let bars = gateway.bars(&minutes("AAPL", 120)).unwrap();
    let end = now.load(Ordering::Acquire);
    let truth = fake.candles("AAPL", BarFeed::Regular, MINUTE, (end - 2 * DAY, end));
    let truth = &truth[truth.len() - bars.len()..];
    assert_eq!(
        bars.iter().map(told).collect::<Vec<_>>(),
        truth
            .iter()
            .map(|row| expected(row, false))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_quote_waits_for_its_figures_and_one_that_is_not_subscribed_says_so() {
    let (_, fake, gateway) = rig(MIDSESSION);
    let prices = gateway.prices(&["AAPL", "BRK B", "NOSUCH"]).unwrap();
    assert_eq!(prices.len(), 2, "one it does not know has none");
    let apple = &prices[0];
    let truth = (apple.last - 0.01, apple.last + 0.01);
    assert!((apple.bid.unwrap() - truth.0).abs() < 1e-3);
    assert!((apple.ask.unwrap() - truth.1).abs() < 1e-3);
    assert_eq!(apple.data_kind, MarketDataKind::Realtime);
    assert_eq!(apple.basis, PriceBasis::Trade);
    assert_eq!((apple.trade_at_ms, apple.closed), (None, false));
    let pair = gateway
        .prices(&["EUR.USD@IDEALPRO.USD.CASH.12087792"])
        .unwrap();
    assert!(pair[0].last > 0.0);
    assert_eq!(
        fake.asked_of("/trsrv/stocks").len(),
        1,
        "asked for together"
    );
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake| fake.availability = 'N');
    assert!(matches!(
        gateway.prices(&["AAPL"]),
        Err(Error::Refused { code: 354, .. })
    ));
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake| fake.availability = 'O');
    assert_eq!(
        gateway.prices(&["AAPL"]),
        Err(Error::Desktop(DesktopFault::Agreement))
    );
}

#[test]
fn a_line_nobody_wants_is_closed() {
    let (_, fake, _) = rig(MIDSESSION);
    let limits = Limits {
        line_idle: Duration::from_millis(200),
        ..quick()
    };
    let gateway = fake.gateway_with(limits, &fake.token(), &fake.identity);
    gateway.prices(&["AAPL", "SPY"]).unwrap();
    assert_eq!(gateway.queue.open_lines(), 2);
    wait_for("the lines close", || {
        fake.asked_of("/unsubscribe").len() == 2 && gateway.queue.open_lines() == 0
    });
}

#[test]
fn a_search_finds_what_trader_workstation_finds_under_the_same_ids() {
    let (_, fake, gateway) = rig(MIDSESSION);
    let find = |query: &str| gateway.search(query).unwrap();
    let apple = find("AAPL");
    let share = &apple[0];
    assert_eq!((share.con_id, share.kind), (265_598, Kind::Stock));
    assert_eq!(
        (share.exchange.as_str(), share.currency.as_str()),
        ("NASDAQ", "USD")
    );
    assert_eq!((share.name.as_str(), share.fund), ("APPLE INC", false));
    assert_eq!(apple.len(), 1, "an issuer is no contract: {apple:?}");
    assert!(find("SPY")[0].fund);
    assert_eq!(find("SPX")[0].kind, Kind::Index);
    let toyota = &find("7203")[0];
    assert_eq!(
        (toyota.con_id, toyota.currency.as_str()),
        (14_016_545, "JPY")
    );
    let pair = &find("EURUSD")[0];
    assert_eq!((pair.ticker.as_str(), pair.kind), ("EUR.USD", Kind::Forex));
    let coin = &find("BTCUSD")[0];
    assert_eq!((coin.con_id, coin.kind), (479_624_278, Kind::Crypto));
    let expiries = find("ES");
    let names: Vec<_> = expiries.iter().map(|share| share.ticker.as_str()).collect();
    assert_eq!(
        names,
        ["ESH7", "ESM7"],
        "the soonest first, and no continuous one"
    );
    assert_eq!(expiries[0].future.as_ref().unwrap().month, Some(202_703));
    assert_eq!(find("ESM7").len(), 1);
    assert!(find("NOSUCHNAME").is_empty());
    assert!(gateway.cached_search("AAPL").is_some());
    let asked = fake.asked().len();
    find("AAPL");
    assert_eq!(fake.asked().len(), asked, "remembered");
}

#[test]
fn an_option_chain_holds_the_strikes_near_the_price_and_its_contracts_have_prices_and_candles() {
    let (_, fake, gateway) = rig(MIDSESSION);
    let first = days_from_civil(2027, 1, 15);
    assert_eq!(
        gateway.option_expiries("AAPL").unwrap(),
        [first, days_from_civil(2027, 1, 22)]
    );
    let contracts = gateway.option_contracts("AAPL", first).unwrap();
    assert_eq!(contracts.len(), 40, "twenty strikes, both sides");
    let parsed: Vec<_> = contracts
        .iter()
        .map(|symbol| option::parse(symbol).unwrap())
        .collect();
    assert!(parsed.iter().all(|contract| contract.expiry_day == first));
    assert!(parsed.iter().any(|contract| contract.right == Right::Put));
    // The share is at about a hundred.
    assert!(
        parsed
            .iter()
            .all(|contract| (50.0..=155.0).contains(&contract.strike()))
    );
    let asked = fake.asked_of("/secdef/info").len();
    let later = gateway
        .option_contracts("AAPL", days_from_civil(2027, 1, 22))
        .unwrap();
    assert_eq!(later.len(), 40);
    assert_eq!(fake.asked_of("/secdef/info").len(), asked, "it came along");
    let marks = gateway.option_marks(&["AAPL270115C00200000"]).unwrap();
    assert!(marks[0].bid.unwrap() < marks[0].ask.unwrap());
    let bars = gateway.bars(&ask(
        "AAPL270115C00200000",
        Timeframe::MINUTE_30,
        BarFeed::Regular,
        20,
    ));
    assert!(bars.unwrap().len() >= 20);
    // Toronto lists the same symbol with options of its own.
    let listed = gateway.option_expiries("SHOP").unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(gateway.option_contracts("SHOP", first).unwrap().len(), 20);
    let asked = fake.asked_of("/secdef/strikes");
    assert_eq!(asked.last().unwrap().query["conid"], "2000");
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake| fake.no_option_dates = true);
    assert_eq!(
        gateway.option_expiries("AAPL"),
        Err(Error::Desktop(DesktopFault::OptionDates))
    );
}

#[test]
fn what_the_program_cannot_give_is_said_without_asking() {
    let (_, fake, gateway) = rig(MIDSESSION);
    let adjusted = ask("AAPL", Timeframe::DAY_1, BarFeed::AdjustedLast, 100);
    assert_eq!(
        gateway.bars(&adjusted),
        Err(Error::Desktop(DesktopFault::AdjustedHistory))
    );
    let continuous = minutes("ES@CME.USD.CONTFUT.711280073", 100);
    assert_eq!(
        gateway.bars(&continuous),
        Err(Error::Desktop(DesktopFault::ContinuousFuture))
    );
    assert!(fake.asked().is_empty());
}

#[test]
fn a_scan_leaves_funds_out_and_names_its_companies() {
    let (_, fake, gateway) = rig(MIDSESSION);
    let preset = Preset::ThreeMonths;
    let found = gateway.stock_scan(preset, preset.defaults()).unwrap();
    let tickers: Vec<_> = found.iter().map(|found| found.ticker.as_str()).collect();
    assert_eq!(tickers, ["AAPL", "BRK.B"]);
    assert_eq!(gateway.stock_name("AAPL").as_deref(), Some("APPLE INC"));
    assert_eq!(fake.asked_of("/scanner/run").len(), 1);
}

/// All that can be sent, whatever is asked, is on the list the stand-in program checks too.
#[test]
fn every_question_goes_to_a_listed_path_with_the_token_and_nothing_else_secret() {
    use super::endpoint::tests::every_one;
    let (_, fake, gateway) = rig(MIDSESSION);
    fake.set(|fake: &mut Behaviour| fake.always.push(("/", 200, json!({"authenticated":true}))));
    for endpoint in every_one() {
        let _ = gateway.queue.ask(endpoint, "AAPL");
    }
    let token = fake.token();
    let asked = fake.asked();
    let paths: std::collections::HashSet<_> = asked
        .iter()
        .map(|asked| (&asked.method, &asked.path))
        .collect();
    // The two that keep the session are asked by the connection itself.
    assert!(paths.len() >= 13, "{paths:?}");
    for asked in &asked {
        assert_eq!(asked.status, 200);
        assert!(!format!("{asked:?}").contains(&token), "only in its header");
    }
    crate::service::diagnostics::record_provider(DataSource::Ibkr, "x", "y", "z");
    assert!(!format!("{:?}", gateway.usage()).contains(&token));
}

#[test]
fn reading_a_chart_again_asks_again() {
    let (_, fake, gateway) = rig(MIDSESSION);
    gateway.bars(&minutes("AAPL", 60)).unwrap();
    let asked = fake.asked_of("/history").len();
    gateway.bars(&minutes("AAPL", 60)).unwrap();
    assert_eq!(fake.asked_of("/history").len(), asked);
    gateway.expire_bars("AAPL", Timeframe::MINUTE_1, Instant::now());
    gateway.bars(&minutes("AAPL", 60)).unwrap();
    assert!(fake.asked_of("/history").len() > asked);
}
