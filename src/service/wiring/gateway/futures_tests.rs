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

/// Runs `work` for each of `count` readers at once.
fn at_once<T: Send>(count: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    std::thread::scope(|scope| {
        let work = &work;
        let jobs: Vec<_> = (0..count).map(|n| scope.spawn(move || work(n))).collect();
        jobs.into_iter().map(|job| job.join().unwrap()).collect()
    })
}

#[test]
fn readers_who_waited_for_a_slow_answer_take_it() {
    // Who comes while the answer takes 40 seconds has a time 40 seconds before it. Here the time
    // is set back instead.
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    fake.options().history_latency = std::time::Duration::from_secs(2);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let rows = at_once(4, |n| {
        if n > 0 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            NOW.store(MIDSESSION - 40_000, Ordering::SeqCst);
        }
        gateway.bars(&newest(Timeframe::MINUTE_5)).unwrap()
    });
    assert_eq!(windows(&fake).len(), 1);
    assert!(rows.iter().all(|rows| !rows.is_empty()));
}

#[test]
fn bars_that_are_there_do_not_wait_for_a_longer_read() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    gateway.bars(&ask).unwrap();
    fake.options().history_latency = std::time::Duration::from_secs(3);
    let took = at_once(2, |n| {
        let deep = n == 0;
        if !deep {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let began = std::time::Instant::now();
        let count = if deep { 4_000 } else { 500 };
        gateway.bars(&BarsRequest { count, ..ask }).unwrap();
        began.elapsed()
    });
    assert!(
        took[0].as_secs() >= 3 && took[1].as_millis() < 500,
        "{took:?}"
    );
}

#[test]
fn a_failure_that_another_reader_got_over_still_tells_the_age_of_what_was_served() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    gateway.bars(&ask).unwrap();
    let go = |by| {
        NOW.fetch_add(by, Ordering::SeqCst);
        fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
    };
    go(40_000);
    let age = |since| gateway.bars_age(MES, None, since).unwrap();
    let began = std::time::Instant::now();
    fake.options().refuse_history = Some((162, "the farm is resting"));
    gateway.bars(&ask).unwrap();
    fake.options().refuse_history = None;
    go(6_000);
    gateway.bars(&ask).unwrap();
    let (old, stale) = age(began);
    assert!(stale && old.as_secs() >= 45, "{old:?}");
    let (new, stale) = age(std::time::Instant::now());
    assert!(!stale && new.as_secs() < 5, "{new:?}");
}

#[test]
fn a_clock_set_back_or_behind_neither_freezes_nor_rereads_a_series() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_1);
    gateway.bars(&ask).unwrap();
    // The program's clock is 40 seconds ahead, so its newest bar opens in this one's future.
    for step in 1..5 {
        NOW.store(MIDSESSION + step * 60_000 - 20_000, Ordering::SeqCst);
        fake.set_now((MIDSESSION + step * 60_000) / 1_000 + 30);
        gateway.bars(&ask).unwrap();
    }
    let sent = windows(&fake);
    assert!(
        sent[1..].iter().all(|sent| sent.contains(" S end=")),
        "{sent:?}"
    );
    fake.options().refuse_history = Some((162, "the farm is resting"));
    NOW.fetch_add(40_000, Ordering::SeqCst);
    gateway.bars(&ask).unwrap();
    fake.options().refuse_history = None;
    NOW.fetch_add(-HOUR, Ordering::SeqCst);
    let before = windows(&fake).len();
    gateway.bars(&ask).unwrap();
    assert!(windows(&fake).len() > before, "it is asked again");
}

#[test]
fn a_new_session_is_read_whole_once_and_the_rest_with_short_reads() {
    static NOW: AtomicI64 = AtomicI64::new(0);
    let fake = program();
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_1);
    let read = |at: i64| {
        NOW.store(at, Ordering::SeqCst);
        fake.set_now(at / 1_000);
        let before = windows(&fake).len();
        gateway.bars(&ask).unwrap();
        windows(&fake).split_off(before)
    };
    read(BREAK - 30_000);
    let whole = |sent: &[String]| sent.iter().filter(|sent| sent.contains(" D end=")).count();
    // Shut: 17:00:35 to 17:58.
    let shut: Vec<_> = (0..12)
        .flat_map(|n| read(BREAK + 35_000 + n * 310_000))
        .collect();
    assert_eq!(whole(&shut), 0, "{shut:?}");
    let opened: Vec<_> = (0..20)
        .flat_map(|n| read(BREAK + HOUR + 5_000 + n * 35_000))
        .collect();
    assert_eq!(whole(&opened), 1, "{opened:?}");
    assert_eq!(opened.len(), 20);
}

#[test]
fn a_market_whose_hours_are_not_known_is_read_as_an_open_one() {
    static NOW: AtomicI64 = AtomicI64::new(BREAK + 90_000);
    let fake = program();
    fake.set_now(BREAK / 1_000 + 90);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let sent = |ticker| {
        let ask = BarsRequest {
            ticker,
            ..newest(Timeframe::DAY_1)
        };
        let before = windows(&fake).len();
        gateway.bars(&ask).unwrap();
        NOW.fetch_add(35_000, Ordering::SeqCst);
        gateway.bars(&ask).unwrap();
        windows(&fake).len() - before
    };
    assert_eq!(sent(MES), 1);
    assert_eq!(sent("FDXM@EUREX.EUR.CONTFUT.711280075"), 2);
}
