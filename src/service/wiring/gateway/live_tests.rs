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
