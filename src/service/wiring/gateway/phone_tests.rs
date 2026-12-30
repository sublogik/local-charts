//! What the phone link reads of the Gateway besides candles: how it stands, whether anything arrives,
//! whether another session has the data and how much room there is. Against the fake Trader
//! Workstation; what the real one does in a competing session is not proven here.

use super::bars::Patience;
use super::fake_tws::FakeTws;
use super::{Connection, GatewayState, LiveFeed, TwsGateway};
use crate::service::notify::Notify;
use local_charts_market::ports::gateway::{BarFeed, BarsRequest, Gateway};
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Timeframe, VenueSymbol};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Wednesday 2026-12-16 10:31:30 in New York.
const MIDSESSION: i64 = 1_797_435_090;

fn rig() -> (FakeTws, Arc<TwsGateway>) {
    let fake = FakeTws::start("127.0.0.1:0").expect("a free port");
    fake.set_now(MIDSESSION);
    let mut gateway = TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(fake.port()),
        reserved_lines: 0,
    });
    gateway.patience = Patience {
        quiet: Duration::from_millis(200),
        now_ms: || MIDSESSION * 1000,
        ..Patience::default()
    };
    (fake, Arc::new(gateway))
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn read_bars(gateway: &TwsGateway) {
    gateway
        .bars(&BarsRequest {
            feed: BarFeed::Regular,
            ticker: "AAPL",
            length: Timeframe::MINUTE_5,
            before_ms: None,
            count: 40,
        })
        .expect("bars");
}

fn price(gateway: &Arc<TwsGateway>, reader: u64) -> LiveFeed {
    gateway.live_feed("AAPL", reader, || Notify::new(|| {}))
}

#[test]
fn the_programs_state_follows_its_link_to_interactive_brokers() {
    let (fake, gateway) = rig();
    assert_eq!(gateway.state(), Some(GatewayState::Unknown));
    gateway.check().expect("connected");
    assert_eq!(gateway.state(), Some(GatewayState::Connected));
    for (code, state) in [
        (1100, GatewayState::SignedOut),
        (1101, GatewayState::Connected),
        (1100, GatewayState::SignedOut),
        (1102, GatewayState::Connected),
    ] {
        fake.signal(code);
        until("the notice is read", || gateway.state() == Some(state));
    }
    // A connection being made says nothing new.
    let held = super::lock(&gateway.link);
    assert_eq!(gateway.state(), None);
    drop(held);
    fake.stop();
    until("it is seen to be gone", || {
        gateway.state() == Some(GatewayState::Closed)
    });
    assert!(gateway.check().is_err());
    assert_eq!(gateway.state(), Some(GatewayState::Closed));
}

/// Asked again after a silence and refused, the request keeps its bars; that is no sign of life.
#[test]
fn a_silent_stream_is_never_said_to_be_updated() {
    let (fake, gateway) = rig();
    fake.options().silent_updates = true;
    read_bars(&gateway);
    fake.options().pacing_gap = Some(Duration::from_secs(60));
    std::thread::sleep(Duration::from_millis(300));
    read_bars(&gateway);
    assert_eq!(fake.requests_of("historical").len(), 2);
    let aapl = VenueSymbol::new(DataSource::Ibkr, "AAPL").in_session(SessionMode::Regular);
    let updated = || gateway.bars_updated(&aapl, Timeframe::MINUTE_5);
    assert_eq!(updated(), None);

    fake.options().silent_updates = false;
    until("an update is noticed", || {
        updated() == Some(MIDSESSION * 1000)
    });
    assert_eq!(gateway.bars_updated(&aapl, Timeframe::MINUTE_1), None);
    let msft = VenueSymbol::new(DataSource::Ibkr, "MSFT").in_session(SessionMode::Regular);
    assert_eq!(gateway.bars_updated(&msft, Timeframe::MINUTE_5), None);
}

#[test]
fn an_update_counts_only_for_charts_using_that_session_feed() {
    let (_fake, gateway) = rig();
    let length = Timeframe::MINUTE_5;
    gateway
        .bars(&BarsRequest {
            ticker: "AAPL",
            length,
            feed: BarFeed::Extended,
            before_ms: None,
            count: 40,
        })
        .expect("extended bars");
    let updated = |session| {
        let market = VenueSymbol::new(DataSource::Ibkr, "AAPL")
            .in_session(session)
            .for_timeframe(length);
        let base = market.plan(length).unwrap().base();
        gateway.bars_updated(&market, base)
    };
    until("the extended stream has an update", || {
        updated(SessionMode::Extended) == Some(MIDSESSION * 1000)
    });
    // Both longer sessions also read the extended tape.
    assert_eq!(updated(SessionMode::Hours23), Some(MIDSESSION * 1000));
    assert_eq!(updated(SessionMode::Hours24), Some(MIDSESSION * 1000));
    assert_eq!(updated(SessionMode::Regular), None);
}

#[test]
fn data_another_session_took_is_said_to_be_taken_until_a_price_comes() {
    let (fake, gateway) = rig();
    gateway.check().expect("connected");
    until("a price", || price(&gateway, 1).price.is_some());
    assert!(!price(&gateway, 1).taken);

    fake.options().data_taken = true;
    until("the notice is read", || price(&gateway, 1).taken);
    assert_eq!(price(&gateway, 1).price, None);

    // The same request goes on by itself, and the desktop and the phone share it.
    fake.options().data_taken = false;
    until("the price is back", || {
        price(&gateway, 1 << 63).price.is_some()
    });
    assert!(!price(&gateway, 1).taken);
    assert_eq!(fake.requests_of("market-data").len(), 1);
}

#[test]
fn what_a_market_is_is_asked_once() {
    let (fake, gateway) = rig();
    gateway.check().expect("connected");
    let listed = gateway.listed("AAPL").expect("an answer");
    assert!(listed.name.is_some_and(|name| !name.is_empty()));
    assert_eq!(listed.exchange.as_deref(), Some("NASDAQ"));
    assert_eq!(listed.tick, Some(0.01));
    gateway.listed("AAPL").expect("the same answer");
    assert_eq!(fake.requests_of("contract").len(), 1);
}

#[test]
fn room_is_what_is_left_of_the_kept_requests() {
    let (_fake, gateway) = rig();
    let empty = gateway.room();
    read_bars(&gateway);
    assert_eq!(gateway.room(), empty - 1);
    // The price of the same market is another kind of request, with as many of its own.
    until("a price", || price(&gateway, 1).price.is_some());
    assert_eq!(gateway.room(), empty - 1);
}
