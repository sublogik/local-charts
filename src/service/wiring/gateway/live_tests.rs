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
