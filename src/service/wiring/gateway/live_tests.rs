//! Optional read-only integration test. No account or order requests. Only the counts and
//! time boundaries of a completed session are checked, never print prices or save them.
use super::{Connection, TwsGateway};
use local_charts_market::ports::fakes::{FixedClock, Rig};
use local_charts_market::venue::candles::{CandleRequest, CandleSource};
use local_charts_market::venues::Venues;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Timeframe, VenueSymbol};
use std::sync::Arc;

#[test]
#[ignore = "requires a local Gateway with historical US equity data and overnight access"]
fn verify_eight_gateway_charts_and_monthly_warmup() {
    let mut context = Rig::new().context();
    context.clock = Arc::new(FixedClock::at(super::lookup::now_ms()));
    context.gateway = Arc::new(TwsGateway::at(Connection {
        host: "127.0.0.1".into(),
        port: Some(4002),
        reserved_lines: 0,
    }));
    let venue = Venues::new(&context).ibkr;
    let tickers = [
        "AMD", "NVDA", "TSLA", "MSFT", "AMZN", "PLTR", "GOOG", "AAPL",
    ];
    for ticker in tickers {
        let stock = VenueSymbol::new(DataSource::Ibkr, ticker).in_session(SessionMode::Hours24);
        let rows = venue
            .fetch_candles(&CandleRequest::latest(&stock, Timeframe::MINUTE_15, 140))
            .expect("15m bars");
        assert_eq!(rows.len(), 140, "{ticker}");
        assert!(rows.windows(2).all(|p| p[0].open_time < p[1].open_time));
    }
    eprintln!("Eight 24h equity charts loaded");
    let stock = VenueSymbol::new(DataSource::Ibkr, "NVDA").in_session(SessionMode::Hours24);
    for tf in [Timeframe::DAY_1, Timeframe::WEEK_1, Timeframe::MONTH_1] {
        let rows = venue
            .fetch_candles(&CandleRequest::latest(&stock, tf, 225))
            .expect("long-term bars");
        eprintln!("{} {} bars", tf.label(), rows.len());
        assert_eq!(rows.len(), 225, "{}", tf.label());
        assert!(rows.windows(2).all(|p| p[0].open_time < p[1].open_time));
    }
}

#[test]
#[ignore = "requires an authenticated local IB Gateway with US stock data on port 4002"]
fn verify_local_gateway_equity_sessions() {
    let mut context = Rig::new().context();
    context.clock = Arc::new(FixedClock::at(super::lookup::now_ms()));
    context.gateway = Arc::new(TwsGateway::at(Connection {
        host: "127.0.0.1".into(),
        port: Some(4002),
        reserved_lines: 0,
    }));
    let venue = Venues::new(&context).ibkr;
    let stock = VenueSymbol::new(DataSource::Ibkr, "NVDA");
    // 2026-12-22 at 20:00 ET to the next evening. A full Wednesday with no early close.
    const START: i64 = 1_797_987_600_000;
    const END: i64 = START + 86_400_000;
    for (hours, offset, expected) in [
        (SessionMode::Regular, 810, 390),
        (SessionMode::Extended, 480, 960),
        (SessionMode::Hours23, 60, 1380),
        (SessionMode::Hours24, 0, 1440),
    ] {
        let ticker = stock.clone().in_session(hours);
        let rows = venue
            .fetch_candles(&CandleRequest::between(
                &ticker,
                Timeframe::MINUTE_1,
                START,
                END,
                1440,
            ))
            .expect("Gateway history");
        eprintln!("{hours:?} {} bars", rows.len());
        assert_eq!(rows.len(), expected, "{hours:?}");
        for (i, bar) in rows.iter().enumerate() {
            assert_eq!(
                bar.open_time,
                START + (offset + i as i64) * 60_000,
                "{hours:?}"
            );
        }
    }
    let ticker = stock.in_session(SessionMode::Hours24);
    for (timeframe, count) in [
        (Timeframe::MINUTE_1, 520),
        (Timeframe::MINUTE_15, 275),
        (Timeframe::WEEK_1, 104),
    ] {
        let bars = venue
            .fetch_candles(&CandleRequest::latest(&ticker, timeframe, count))
            .expect("chart");
        eprintln!("{} {} bars", timeframe.label(), bars.len());
        assert_eq!(bars.len(), count, "{}", timeframe.label());
        assert!(
            bars.windows(2)
                .all(|pair| pair[0].open_time < pair[1].open_time)
        );
        assert!(
            bars.iter()
                .all(|bar| bar.low <= bar.high && bar.volume.is_finite())
        );
    }
}

/// Times the switch people feel: eight 24-hour US stock charts with the desk studies go from
/// daily to 30 minutes together, through the app's own chart workers. Prints times and counts
/// only, never prices. Read-only. Run alone, with `LOCAL_CHARTS_GATEWAY_PORT` if it is not 4002.
#[test]
#[ignore = "requires an authenticated local IB Gateway with US stock data"]
fn measure_eight_charts_switching_from_daily_to_thirty_minutes() {
    use crate::host::pine::chart::{ChartFrame, ChartRuns, Series};
    use crate::model::study_templates::Starter;
    use crate::service::work_queue::start_for;
    use local_charts_pine::compiler::program::SymbolInfo;
    use std::time::{Duration, Instant};

    let port = std::env::var("LOCAL_CHARTS_GATEWAY_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(4002);
    crate::service::ibkr::apply(Connection {
        host: "127.0.0.1".into(),
        port: Some(port),
        reserved_lines: 0,
    });
    let tickers = [
        "AAPL", "MSFT", "NVDA", "HOOD", "PLTR", "AMD", "TSLA", "QCOM",
    ];
    let load = |phase: &str, tf: Timeframe| {
        let before = crate::service::ibkr::activity();
        let start = Instant::now();
        let mut times: Vec<(Duration, Duration, Duration)> = std::thread::scope(|scope| {
            let panes: Vec<_> = tickers
                .iter()
                .map(|&ticker| {
                    scope.spawn(move || {
                        let market = VenueSymbol::new(DataSource::Ibkr, ticker)
                            .in_session(SessionMode::Hours24)
                            .for_timeframe(tf);
                        let wanted = market.clone();
                        let bars = start_for(DataSource::Ibkr, None, move || {
                            crate::service::ibkr::day_session_first(&wanted, tf, 500)
                                .unwrap_or_else(|| {
                                    crate::service::fetch_klines_live(&wanted, tf, 500)
                                        .map(|live| live.candles)
                                })
                        })
                        .wait()
                        .expect("a chart worker answers")
                        .unwrap_or_else(|e| panic!("{ticker}: {e:?}"));
                        assert!(bars.len() > 100, "{ticker}: {} bars", bars.len());
                        let candles = start.elapsed();
                        // The nights, as the chart asks for them once its day session is drawn.
                        let (sender, nights) = std::sync::mpsc::channel();
                        let whole = market.clone();
                        crate::service::work_queue::submit_for_nights(move || {
                            let read = crate::service::fetch_klines_live(&whole, tf, 500);
                            let _ = sender.send((read.map(|_| ()), start.elapsed()));
                        });
                        let chart = ChartFrame {
                            series: Series {
                                adjusted_history: None,
                                symbol: SymbolInfo::of_market(
                                    DataSource::Ibkr,
                                    ticker,
                                    market.session(),
                                ),
                                timeframe: Some(tf),
                                construction: None,
                                bar_seconds: None,
                            },
                            bars: &bars,
                            theme: Default::default(),
                            visible_range: None,
                            replayed: false,
                        };
                        let ctx = eframe::egui::Context::default();
                        let studies = Starter::Desk.studies(tf).scripts;
                        let mut runs = ChartRuns::default();
                        while !studies
                            .iter()
                            .filter(|s| s.visible)
                            .all(|s| runs.output(s.id).is_some() || runs.error(s.id).is_some())
                        {
                            runs.update(&ctx, &chart, &studies);
                            assert!(start.elapsed() < Duration::from_secs(90), "{ticker}");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        let failed = studies.iter().filter(|s| runs.error(s.id).is_some());
                        assert_eq!(failed.count(), 0, "{ticker}: a study failed");
                        let studies = start.elapsed();
                        let (read, whole) = nights.recv().expect("a night worker answers");
                        read.unwrap_or_else(|e| panic!("{ticker}: {e:?}"));
                        (candles, studies, whole)
                    })
                })
                .collect();
            panes.into_iter().map(|p| p.join().unwrap()).collect()
        });
        let after = crate::service::ibkr::activity();
        times.sort();
        let studies = times.iter().map(|t| t.1).max().unwrap();
        let whole = times.iter().map(|t| t.2).max().unwrap();
        eprintln!(
            "{phase}: first={:.2?} median={:.2?} last={:.2?} studies={studies:.2?} nights={whole:.2?} streams={} pages={} refused={}",
            times[0].0,
            times[3].0,
            times[7].0,
            after.live - before.live,
            after.pages - before.pages,
            after.refused - before.refused,
        );
        assert_eq!(
            after.refused, before.refused,
            "the Gateway refused a request"
        );
    };
    load("daily, cold", Timeframe::DAY_1);
    std::thread::sleep(Duration::from_secs(8));
    load("switch to 30m", Timeframe::MINUTE_30);
    std::thread::sleep(Duration::from_secs(8));
    load("switch to 15m", Timeframe::MINUTE_15);
}

/// How often a chart's live price really moves. Read only: market data lines, closed at the end.
#[test]
#[ignore = "requires a signed-in local Gateway during market hours"]
fn measure_how_often_live_prices_arrive() {
    use crate::service::notify::Notify;
    use local_charts_market::ports::gateway::Gateway;
    use std::time::{Duration, Instant};
    const MARKETS: [&str; 5] = [
        "ES@CME.USD.CONTFUT.1",
        "NQ@CME.USD.CONTFUT.1",
        "CL@NYMEX.USD.CONTFUT.1",
        "AAPL",
        "VIX@CBOE.USD.IND.13455763",
    ];
    let gateway = Arc::new(TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: None,
        reserved_lines: 0,
    }));
    gateway.check().expect("a signed-in Gateway");
    let start = Instant::now();
    let mut seen = MARKETS.map(|_| (None, 0_usize, start, Duration::ZERO));
    while start.elapsed() < Duration::from_secs(40) {
        for (ticker, held) in MARKETS.iter().zip(&mut seen) {
            let feed = gateway.live_feed(ticker, 1, || Notify::new(|| {}));
            if feed.price.is_some() && feed.price != held.0 {
                if held.1 > 0 {
                    held.3 = held.3.max(held.2.elapsed());
                }
                *held = (feed.price, held.1 + 1, Instant::now(), held.3);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for (ticker, held) in MARKETS.iter().zip(&seen) {
        let delayed = gateway.live_feed(ticker, 1, || Notify::new(|| {})).delayed;
        eprintln!(
            "{ticker}: prices={} longest_gap={:.1?} delayed={delayed}",
            held.1, held.3
        );
    }
}

/// What a daily bar asked with extended hours is made of: its numbers beside the regular bar's and
/// beside the same day's half hours, added up over each span of hours it could mean. Read only,
/// historical bars alone.
#[test]
#[ignore = "requires a signed-in local Gateway with US stock data on port 4002"]
fn measure_what_an_extended_daily_bar_includes() {
    use local_charts_market::ports::gateway::{Bar, BarFeed, BarsRequest, Gateway, Stamp};
    use local_charts_market_core::market::session::open_ms;
    use std::time::{Duration, Instant};
    const HOUR: i64 = 3_600_000;
    let gateway = Arc::new(TwsGateway::at(Connection {
        host: "127.0.0.1".into(),
        port: Some(4002),
        reserved_lines: 0,
    }));
    let now = super::lookup::now_ms();
    let read = |feed, length, count, before_ms| {
        let start = Instant::now();
        let answer = gateway.bars(&BarsRequest {
            feed,
            ticker: "AAPL",
            length,
            count,
            before_ms,
        });
        eprintln!(
            "{feed:?} {} count={count} dated={} -> {:?} in {:.1?}",
            length.label(),
            before_ms.is_some(),
            answer.as_ref().map(Vec::len),
            start.elapsed()
        );
        answer.unwrap_or_default()
    };
    let day = |bar: &Bar| match bar.stamp {
        Stamp::Day(day) => day,
        Stamp::Instant(ms) => panic!("a daily bar without a date: {ms}"),
    };
    let show = |name: &str, bar: Option<&Bar>| {
        if let Some(b) = bar {
            eprintln!(
                "  {name:<22} O {:.2} H {:.2} L {:.2} C {:.2} V {:?}",
                b.open, b.high, b.low, b.close, b.volume
            );
        } else {
            eprintln!("  {name:<22} none");
        }
    };
    let regular = read(BarFeed::Regular, Timeframe::DAY_1, 8, Some(now));
    let extended = read(BarFeed::Extended, Timeframe::DAY_1, 8, Some(now));
    let kept = read(BarFeed::Extended, Timeframe::DAY_1, 8, None);
    let early = read(BarFeed::Overnight, Timeframe::DAY_1, 8, Some(now));
    let halves = read(BarFeed::Extended, Timeframe::MINUTE_30, 330, Some(now));
    let nights = read(BarFeed::Overnight, Timeframe::MINUTE_30, 330, Some(now));
    let span = |rows: &[Bar], day: i64, from: i64, to: i64| -> Option<Bar> {
        let open = open_ms(day);
        let inside: Vec<_> = rows
            .iter()
            .filter(|b| match b.stamp {
                Stamp::Instant(at) => (open + from * HOUR / 2..open + to * HOUR / 2).contains(&at),
                Stamp::Day(_) => false,
            })
            .collect();
        Some(Bar {
            stamp: Stamp::Day(day),
            open: inside.first()?.open,
            high: inside.iter().map(|b| b.high).fold(f64::MIN, f64::max),
            low: inside.iter().map(|b| b.low).fold(f64::MAX, f64::min),
            close: inside.last()?.close,
            volume: Some(inside.iter().filter_map(|b| b.volume).sum()),
        })
    };
    for bar in regular.iter().rev().take(5) {
        let date = day(bar);
        let of = |rows: &[Bar]| rows.iter().find(|b| day(b) == date).cloned();
        eprintln!("day {date}");
        show("daily regular", Some(bar));
        show("daily extended", of(&extended).as_ref());
        show("daily extended, kept", of(&kept).as_ref());
        show("daily EARLY", of(&early).as_ref());
        // Half hours from the 09:30 open.
        show("30m 09:30-16:00", span(&halves, date, 0, 13).as_ref());
        show("30m 04:00-20:00", span(&halves, date, -11, 21).as_ref());
        let whole = span(&halves, date, -25, 21);
        show("30m 21:00-20:00", whole.as_ref());
        if date != day(regular.last().expect("days")) {
            // The day still trading moves between the requests.
            assert_eq!(
                of(&extended),
                whole,
                "all the exchanges traded from 21:00 to 20:00"
            );
        }
        show("30m 21:00-04:00", span(&halves, date, -25, -11).as_ref());
        show(
            "30m EARLY 20:00-04:00",
            span(&nights, date, -27, -11).as_ref(),
        );
    }
    // A page ends where the oldest candle held opens, 19:00 New York in winter. Ended there, does
    // the day before it still come whole?
    let held = &extended[extended.len() - 2];
    let whole = &extended[extended.len() - 3];
    let raw = read(
        BarFeed::Extended,
        Timeframe::DAY_1,
        3,
        Some(day(held) * 86_400_000),
    );
    show("whole day", Some(whole));
    show("page to its stamp", raw.last());
    assert_eq!(raw.last(), Some(whole));
    let mut context = Rig::new().context();
    context.clock = Arc::new(FixedClock::at(now));
    context.gateway = gateway.clone();
    let share = VenueSymbol::new(DataSource::Ibkr, "AAPL").in_session(SessionMode::ExtendedDays);
    let page = Venues::new(&context)
        .ibkr
        .fetch_candles(&CandleRequest::between(
            &share,
            Timeframe::DAY_1,
            0,
            day(held) * 86_400_000,
            3,
        ))
        .expect("an older page");
    assert_eq!(page.len(), 3);
    assert_eq!(page[2].open_time, day(whole) * 86_400_000);
    assert_eq!(
        (page[2].close, Some(page[2].volume)),
        (whole.close, whole.volume)
    );
    let start = Instant::now();
    let mut last = kept.last().cloned();
    while start.elapsed() < Duration::from_secs(16) {
        std::thread::sleep(Duration::from_secs(2));
        let next = gateway
            .bars(&BarsRequest {
                feed: BarFeed::Extended,
                ticker: "AAPL",
                length: Timeframe::DAY_1,
                count: 8,
                before_ms: None,
            })
            .expect("the kept request");
        if next.last() != last.as_ref() {
            last = next.last().cloned();
            show("kept moved to", last.as_ref());
        }
    }
}

/// How far back a daily bar asked with extended hours holds more than the regular session, year by
/// year, and since when the exchanges' night is in it; then that 2007 has them for shares of other
/// exchanges, where a chart of such days starts. Read only, thirteen historical requests.
#[test]
#[ignore = "requires a signed-in local Gateway with US stock data on port 4002"]
fn measure_how_far_back_extended_daily_bars_go() {
    use local_charts_market::ports::gateway::{Bar, BarFeed, BarsRequest, Gateway, Stamp};
    use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
    use local_charts_market_core::market::session::{self, local_day};
    use std::collections::BTreeMap;
    const DAY: i64 = 86_400_000;
    let gateway = TwsGateway::at(Connection {
        host: "127.0.0.1".into(),
        port: Some(4002),
        reserved_lines: 0,
    });
    let read_of = |ticker, feed, length, count, before_ms| {
        let answer = gateway.bars(&BarsRequest {
            feed,
            ticker,
            length,
            count,
            before_ms: Some(before_ms),
        });
        eprintln!(
            "{ticker} {feed:?} {} -> {:?}",
            length.label(),
            answer.as_ref().map(Vec::len)
        );
        answer.unwrap_or_default()
    };
    let read = |feed, length, count, before_ms| read_of("AAPL", feed, length, count, before_ms);
    let key = |bar: &Bar| match bar.stamp {
        Stamp::Day(day) => day,
        Stamp::Instant(ms) => ms,
    };
    let now = super::lookup::now_ms();
    let mut years: BTreeMap<i64, (usize, usize, usize)> = BTreeMap::new();
    let mut days: BTreeMap<i64, Bar> = BTreeMap::new();
    for end in [now, days_from_civil(2012, 1, 1) * DAY] {
        let regular = read(BarFeed::Regular, Timeframe::DAY_1, 3_700, end);
        let extended = read(BarFeed::Extended, Timeframe::DAY_1, 3_700, end);
        let regular: BTreeMap<_, _> = regular.iter().map(|b| (key(b), b)).collect();
        for bar in extended {
            let day = key(&bar);
            let year = years.entry(civil_from_days(day).0).or_default();
            year.0 += 1;
            if let Some(other) = regular.get(&day) {
                year.1 += usize::from(bar.volume > other.volume);
                year.2 += usize::from(bar.open != other.open || bar.close != other.close);
            }
            days.insert(day, bar);
        }
    }
    for (year, (all, volume, prices)) in years {
        eprintln!("{year}: {all} days, more volume {volume}, other open or close {prices}");
    }
    for (y, m, d) in [(2006, 6, 16), (2016, 6, 17)] {
        let halves = read(
            BarFeed::Extended,
            Timeframe::MINUTE_30,
            64,
            days_from_civil(y, m, d) * DAY,
        );
        let mut sums: BTreeMap<i64, (f64, f64, f64, f64, f64)> = BTreeMap::new();
        for b in &halves {
            let sum = sums
                .entry(session::trade_date(key(b) + 1))
                .or_insert((b.open, b.high, b.low, b.close, 0.0));
            *sum = (
                sum.0,
                sum.1.max(b.high),
                sum.2.min(b.low),
                b.close,
                sum.4 + b.volume.unwrap_or(0.0),
            );
        }
        for (day, sum) in sums {
            eprintln!(
                "{:?} 30m {sum:?} daily {:?}",
                civil_from_days(day),
                days.get(&day)
                    .map(|b| (b.open, b.high, b.low, b.close, b.volume))
            );
        }
    }
    let halves = read(BarFeed::Extended, Timeframe::MINUTE_30, 5_000, now);
    let nights: std::collections::BTreeSet<_> = halves
        .iter()
        .map(key)
        .filter(|at| {
            let of_day = at - session::midnight_ms(local_day(*at));
            !(4 * 3_600_000..20 * 3_600_000).contains(&of_day)
        })
        .map(|at| civil_from_days(session::trade_date(at + 1)))
        .collect();
    eprintln!(
        "half hours since {:?}; {} dates with a night, first {:?}",
        halves.first().map(|b| civil_from_days(local_day(key(b)))),
        nights.len(),
        nights.iter().take(3).collect::<Vec<_>>()
    );
    for ticker in ["KO", "SPY", "JPM"] {
        let [regular, extended] = [BarFeed::Regular, BarFeed::Extended].map(|feed| {
            let end = days_from_civil(2008, 1, 1);
            let mut bars = read_of(ticker, feed, Timeframe::DAY_1, 260, end * DAY);
            bars.retain(|bar| key(bar) >= days_from_civil(2007, 1, 1));
            bars
        });
        let more = regular
            .iter()
            .zip(&extended)
            .filter(|(regular, extended)| {
                key(regular) == key(extended) && extended.volume > regular.volume
            })
            .count();
        eprintln!("{ticker} 2007: {} days, more volume {more}", regular.len());
        assert!(more > 240, "{ticker}");
    }
}
