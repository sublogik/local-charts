//! How a continuous future's bars are kept current: short reads joined to the ones held, seldom
//! while its market is shut, and never lost to a refresh that fails.
use super::fake_tws::FakeTws;
use super::{Connection, TwsGateway};
use local_charts_market::ports::gateway::{Bar, BarFeed, BarsRequest, Error, Gateway, Stamp};
use local_charts_market_core::Timeframe;
use std::sync::atomic::{AtomicI64, Ordering};

const MES: &str = "MES@CME.USD.CONTFUT.711280073";
/// Wednesday 2026-12-16 10:31:30 in New York.
const MIDSESSION: i64 = 1_797_435_090_000;
const HOUR: i64 = 3_600_000;
/// The same day, 17:00.
const BREAK: i64 = MIDSESSION + 6 * HOUR + 28 * 60_000 + 30_000;

fn program() -> FakeTws {
    let fake = FakeTws::start("127.0.0.1:0").unwrap();
    fake.options().on_globex = true;
    fake
}

fn reader(fake: &FakeTws, now_ms: fn() -> i64) -> TwsGateway {
    let mut gateway = TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(fake.port()),
        reserved_lines: 0,
    });
    gateway.patience.now_ms = now_ms;
    gateway
}

fn newest(length: Timeframe) -> BarsRequest<'static> {
    BarsRequest {
        ticker: MES,
        length,
        feed: BarFeed::Extended,
        before_ms: None,
        count: 500,
    }
}

fn windows(fake: &FakeTws) -> Vec<String> {
    let sent = fake.requests_of("historical");
    sent.into_iter().map(|request| request.detail).collect()
}

#[test]
fn short_refreshes_leave_the_same_bars_as_a_whole_read() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let now = || NOW.load(Ordering::SeqCst);
    let fake = program();
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let same = |length| {
        let whole = reader(&fake, || NOW.load(Ordering::SeqCst))
            .bars(&newest(length))
            .unwrap();
        assert_eq!(gateway.bars(&newest(length)).unwrap(), whole, "{}", now());
    };
    let go = |to: i64| {
        NOW.store(to, Ordering::SeqCst);
        fake.set_now(to / 1_000);
    };
    for length in [Timeframe::MINUTE_1, Timeframe::MINUTE_30, Timeframe::DAY_1] {
        go(MIDSESSION);
        gateway.bars(&newest(length)).unwrap();
        let before = windows(&fake).len();
        for step in [37_000, 61_000, 190_000, 30 * 60_000, 2 * HOUR] {
            go(now() + step);
            same(length);
        }
        let sent = windows(&fake).split_off(before);
        let short = sent.iter().filter(|sent| {
            sent.contains(" S end=") || (length == Timeframe::DAY_1 && sent.contains(" D end="))
        });
        assert_eq!(short.count(), 5, "{sent:?}");
        // Over the break and into the next trading day.
        for at in [
            BREAK - 10_000,
            BREAK + 90_000,
            BREAK + HOUR + 5_000,
            BREAK + 2 * HOUR,
        ] {
            go(at);
            if at != BREAK + 90_000 {
                same(length);
            }
        }
        // A roll that restates the series replaces all of it.
        go(BREAK + 3 * HOUR);
        fake.options().restated = 1.01;
        same(length);
        fake.options().restated = 1.0;
        gateway.daily.clear();
    }
}

#[test]
fn a_refresh_that_fails_keeps_the_bars_and_says_how_old_they_are() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    let stale = || {
        let age = gateway.bars_age(MES, Some(Timeframe::MINUTE_5), std::time::Instant::now());
        age.filter(|(_, stale)| *stale).map(|(age, _)| age)
    };
    let held = gateway.bars(&ask).unwrap();
    assert_eq!(stale(), None);

    fake.options().refuse_history = Some((162, "the farm is resting"));
    NOW.fetch_add(40_000, Ordering::SeqCst);
    fake.set_now(MIDSESSION / 1_000 + 40);
    assert_eq!(gateway.bars(&ask).unwrap(), held);
    assert!(stale().is_some_and(|age| age.as_secs() >= 39));
    // The next chart gets them too, without another request.
    let sent = windows(&fake).len();
    assert_eq!(gateway.bars(&ask).unwrap(), held);
    assert_eq!(windows(&fake).len(), sent);
    // What was never held is still an error.
    let deeper = gateway.bars(&BarsRequest {
        count: 4_000,
        ..ask
    });
    assert!(matches!(deeper, Err(Error::Refused { .. })), "{deeper:?}");

    // An answer the person has to act on is one, though there are bars.
    NOW.fetch_add(6_000, Ordering::SeqCst);
    fake.options().refuse_history = Some((162, "No market data permissions for CME"));
    assert!(matches!(gateway.bars(&ask), Err(Error::Refused { .. })));
    fake.options().refuse_history = None;
    NOW.fetch_add(60_000, Ordering::SeqCst);
    fake.set_now(MIDSESSION / 1_000 + 100);
    let caught_up = gateway.bars(&ask).unwrap();
    assert_ne!(caught_up, held);
    assert_eq!(stale(), None);
}

#[test]
fn a_shut_market_is_seldom_asked_and_read_again_as_it_opens() {
    static NOW: AtomicI64 = AtomicI64::new(BREAK + 90_000);
    let fake = program();
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    let mut last = None;
    while NOW.load(Ordering::SeqCst) < BREAK + HOUR {
        fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
        last = gateway
            .bars(&ask)
            .unwrap()
            .last()
            .map(|bar: &Bar| bar.stamp);
        NOW.fetch_add(5_000, Ordering::SeqCst);
    }
    assert_eq!(last, Some(Stamp::Instant(BREAK - 5 * 60_000)));
    let shut = windows(&fake).len();
    assert!(shut <= 13, "{shut}");
    NOW.store(BREAK + HOUR + 5_000, Ordering::SeqCst);
    fake.set_now((BREAK + HOUR) / 1_000 + 5);
    let opened = gateway.bars(&ask).unwrap();
    assert_eq!(opened.last().unwrap().stamp, Stamp::Instant(BREAK + HOUR));
}
