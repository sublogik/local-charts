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

/// The bars of `ask`, and how old they are told to be where they are stale.
fn told(gateway: &TwsGateway, ask: &BarsRequest<'_>) -> (Result<Vec<Bar>, Error>, Option<u64>) {
    let (bars, served) = crate::service::served::collect(|| gateway.bars(ask));
    (bars, served.stale.then_some(served.age.as_secs()))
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
        // The read that finds it leaves the old ones, and says so.
        assert!(told(&gateway, &newest(length)).1.is_some());
        same(length);
        fake.options().restated = 1.0;
        gateway.continuous.renew();
    }
}

#[test]
fn a_refresh_that_fails_keeps_the_bars_and_says_how_old_they_are() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    let (held, stale) = told(&gateway, &ask);
    let held = held.unwrap();
    assert_eq!(stale, None);

    fake.options().refuse_history = Some((162, "HMDS query returned no data"));
    NOW.fetch_add(40_000, Ordering::SeqCst);
    fake.set_now(MIDSESSION / 1_000 + 40);
    let (bars, stale) = told(&gateway, &ask);
    assert_eq!(bars.unwrap(), held);
    assert!(stale.is_some_and(|age| age >= 39));
    // The next chart gets them too, without another request.
    let sent = windows(&fake).len();
    let (bars, stale) = told(&gateway, &ask);
    assert_eq!(bars.unwrap(), held);
    assert!(stale.is_some());
    assert_eq!(windows(&fake).len(), sent);
    // What was never held is still an error.
    let deeper = gateway.bars(&BarsRequest {
        count: 4_000,
        ..ask
    });
    assert!(matches!(deeper, Err(Error::Refused { .. })), "{deeper:?}");

    // A refusal that says why is an answer, though there are bars, and is asked for ever less.
    for words in [
        "No market data permissions for CME",
        "Trading TWS session is connected from a different IP address",
    ] {
        fake.options().refuse_history = Some((162, words));
        NOW.fetch_add(300_000, Ordering::SeqCst);
        let before = windows(&fake).len();
        for _ in 0..24 {
            NOW.fetch_add(5_000, Ordering::SeqCst);
            let answer = gateway.bars(&ask);
            assert!(matches!(answer, Err(Error::Refused { .. })), "{answer:?}");
        }
        let sent = windows(&fake).len() - before;
        assert!((1..=5).contains(&sent), "{sent}");
    }
    fake.options().refuse_history = None;
    NOW.fetch_add(300_000, Ordering::SeqCst);
    fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
    let (caught_up, stale) = told(&gateway, &ask);
    assert_ne!(caught_up.unwrap(), held);
    assert_eq!(stale, None);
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
    assert!(shut <= 5, "{shut}");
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
fn continuous_aliases_share_the_window_and_its_reload_across_front_ids() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let saved = newest(Timeframe::MINUTE_30);
    let found = BarsRequest {
        ticker: "MES@CME.USD.CONTFUT.811280073",
        ..saved
    };
    let held = gateway.bars(&saved).unwrap();
    assert_eq!(gateway.bars(&found).unwrap(), held);
    let sent = windows(&fake);
    assert_eq!(sent.len(), 1, "{sent:?}");

    // Once the wait has passed a reload from either chart refreshes both,
    // replacing the previous contract's history in full.
    NOW.store(MIDSESSION + 16_000, Ordering::SeqCst);
    fake.set_now(MIDSESSION / 1_000 + 16);
    fake.options().restated = 0.9;
    gateway.expire_bars(found.ticker, found.length, std::time::Instant::now());
    let rolled = gateway.bars(&saved).unwrap();
    assert_ne!(rolled.first().unwrap().open, held.first().unwrap().open);
    assert_eq!(gateway.bars(&found).unwrap(), rolled);
    assert_eq!(windows(&fake).len(), 2);

    // A roll nobody reloads for: the refresh of one listing does not join, so both keep the bars
    // of one contract, and the next read gives both all of the other's.
    let go = |after: i64| {
        NOW.store(MIDSESSION + after, Ordering::SeqCst);
        fake.set_now((MIDSESSION + after) / 1_000);
    };
    fake.options().restated = 1.1;
    go(60_000);
    assert_eq!(told(&gateway, &found), (Ok(rolled.clone()), Some(44)));
    let next = gateway.bars(&saved).unwrap();
    assert_eq!(gateway.bars(&found).unwrap(), next);
    assert_eq!(windows(&fake).len(), 4);
    let anew = reader(&fake, || NOW.load(Ordering::SeqCst));
    assert_eq!(anew.bars(&found).unwrap(), next);

    // The exchange is on the wire and must still distinguish windows.
    let _ = gateway.bars(&BarsRequest {
        ticker: "MES@CBOT.USD.CONTFUT.811280073",
        ..found
    });
    assert!(windows(&fake).last().unwrap().contains("via=CBOT"));
}

#[test]
fn a_reader_is_told_of_its_own_answer_and_not_of_anothers() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    gateway.bars(&ask).unwrap();
    gateway.bars(&newest(Timeframe::MINUTE_1)).unwrap();
    let go = |by| {
        NOW.fetch_add(by, Ordering::SeqCst);
        fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
    };
    go(40_000);
    let ((), served) = crate::service::served::collect(|| {
        fake.options().refuse_history = Some((162, "HMDS query returned no data"));
        assert!(told(&gateway, &ask).1.is_some_and(|age| age >= 40));
        fake.options().refuse_history = None;
        // Another length of the same market, and a longer read of the same one.
        assert_eq!(told(&gateway, &newest(Timeframe::MINUTE_1)).1, None);
        let deep = BarsRequest {
            count: 4_000,
            ..ask
        };
        assert_eq!(told(&gateway, &deep).1, None);
    });
    assert_eq!(served, crate::service::served::Served::default());
    go(16_000);
    assert_eq!(told(&gateway, &ask).1, None);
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
    fake.options().refuse_history = Some((162, "HMDS query returned no data"));
    NOW.fetch_add(40_000, Ordering::SeqCst);
    gateway.bars(&ask).unwrap();
    fake.options().refuse_history = None;
    NOW.fetch_add(-HOUR, Ordering::SeqCst);
    let before = windows(&fake).len();
    gateway.bars(&ask).unwrap();
    assert!(windows(&fake).len() > before, "it is asked again");
}

#[test]
fn a_reload_does_not_resend_the_tail_as_the_same_whole_window() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    // At midsession the tenth preceding daily bar opened fourteen days ago.
    // The tail including those bars asks for the same duration as this chart.
    let ask = BarsRequest {
        count: 16,
        ..newest(Timeframe::DAY_1)
    };
    let read = |after: i64| {
        NOW.store(MIDSESSION + after, Ordering::SeqCst);
        fake.set_now((MIDSESSION + after) / 1_000);
        told(&gateway, &ask)
    };
    assert_eq!(read(0).0.unwrap().len(), 16);
    let (latest, age) = read(40_000);
    assert_eq!(age, None);
    let held = latest.unwrap();
    let sent = windows(&fake);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0], sent[1]);

    gateway.expire_bars(MES, ask.length, std::time::Instant::now());
    assert_eq!(read(41_000), (Ok(held), Some(1)));
    assert_eq!(windows(&fake), sent);
    let (next, stale) = read(55_000);
    assert_eq!(stale, None);
    assert_eq!(next.unwrap().len(), 16);
    assert_eq!(windows(&fake).len(), 3);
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

#[test]
fn after_a_weekend_no_refresh_asks_for_more_than_the_whole_page() {
    /// Sunday 2026-12-20 18:00 in New York.
    const OPENS: i64 = BREAK + 4 * 24 * HOUR + HOUR;
    static NOW: AtomicI64 = AtomicI64::new(0);
    let fake = program();
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    for length in [
        Timeframe::MINUTE_1,
        Timeframe::MINUTE_5,
        Timeframe::MINUTE_30,
    ] {
        let ask = newest(length);
        let before = windows(&fake).len();
        for n in 0..12 {
            let at = OPENS + 5_000 + n * 65_000;
            NOW.store(at, Ordering::SeqCst);
            fake.set_now(at / 1_000);
            gateway.bars(&ask).unwrap();
        }
        let sent = windows(&fake).split_off(before);
        let days = |sent: &String| {
            let (before, _) = sent.split_once(" D end=")?;
            before.rsplit(' ').next()?.parse::<i64>().ok()
        };
        let whole = days(&sent[0]).unwrap();
        assert!(
            sent.iter().filter_map(days).all(|days| days <= whole),
            "{sent:?}"
        );
    }
}

#[test]
fn longer_readers_share_the_same_continuous_wire_window() {
    // Fewer sessions than a full Globex history. The window is complete even though the
    // number of bars in it is smaller than either reader asked for.
    let fake = program();
    fake.options().on_globex = false;
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || MIDSESSION);
    let read = |count| {
        let ask = BarsRequest {
            count,
            ..newest(Timeframe::MINUTE_30)
        };
        let (answer, age) = told(&gateway, &ask);
        assert_eq!(age, None);
        answer.unwrap()
    };
    // 500 and 501 hourly candles both ask for 24 days of half hours.
    let held = read(1_002);
    assert!(!held.is_empty() && held.len() < 1_002);
    assert_eq!(read(1_004), held);
    let sent = windows(&fake);
    assert_eq!(sent.len(), 1, "{sent:?}");

    // A longer window may go straight out. Above the ceiling all counts mean one year.
    assert!(read(1_048).len() > held.len());
    let capped = read(17_000);
    assert_eq!(read(18_000), capped);
    let sent = windows(&fake);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_ne!(sent[0], sent[1]);
    assert_ne!(sent[1], sent[2]);
}

#[test]
fn a_short_reader_leaves_the_page_as_long_as_it_was() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::DAY_1);
    gateway.bars(&ask).unwrap();
    NOW.fetch_add(24 * HOUR, Ordering::SeqCst);
    fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
    let glance = BarsRequest { count: 31, ..ask };
    assert_eq!(gateway.bars(&glance).unwrap().len(), 31);
    let sent = windows(&fake).len();
    assert_eq!(gateway.bars(&ask).unwrap().len(), 500);
    assert_eq!(windows(&fake).len(), sent);

    // A later whole refresh fails for its length. A short reader after the wait
    // must not replace the held chart with its own much shorter window.
    NOW.fetch_add(24 * HOUR, Ordering::SeqCst);
    fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
    fake.options().refuse_history = Some((162, "Historical data duration too long"));
    assert!(gateway.bars(&ask).unwrap_err().is_for_its_length());
    // Nor does it send that same window again, at once or after the wait more than once.
    let refused = windows(&fake).len();
    for (wait, sent) in [(0, 0), (15_000, 1), (15_000, 1)] {
        NOW.fetch_add(wait, Ordering::SeqCst);
        fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
        assert!(gateway.bars(&glance).is_err());
        assert_eq!(windows(&fake).len(), refused + sent);
    }
    fake.options().refuse_history = None;
    NOW.fetch_add(15_000, Ordering::SeqCst);
    fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
    assert_eq!(gateway.bars(&glance).unwrap().len(), 31);
    let sent = windows(&fake).len();
    assert_eq!(gateway.bars(&ask).unwrap().len(), 500);
    assert_eq!(windows(&fake).len(), sent);
}

/// Every distinct window of thirty charts, each refreshed as a chart does it, while the program
/// refuses all: how many requests went out in the worst ten minutes, and in all.
fn storm(
    now: &'static AtomicI64,
    read: fn() -> i64,
    from: i64,
    hours: i64,
    held: bool,
) -> [usize; 2] {
    const MARKETS: [&str; 6] = [
        MES,
        "MNQ@CME.USD.CONTFUT.711280074",
        "FDXM@EUREX.EUR.CONTFUT.711280075",
        "MCL@NYMEX.USD.CONTFUT.711280076",
        "MGC@COMEX.USD.CONTFUT.711280077",
        "ZQA@CME.USD.CONTFUT.9200000",
    ];
    const LENGTHS: [Timeframe; 5] = [
        Timeframe::MINUTE_1,
        Timeframe::MINUTE_5,
        Timeframe::MINUTE_15,
        Timeframe::MINUTE_30,
        Timeframe::DAY_1,
    ];
    let fake = program();
    let gateway = reader(&fake, read);
    let _ = gateway.meter.pace.unpaced();
    let go = |at: i64| {
        now.store(at, Ordering::SeqCst);
        fake.set_now(at / 1_000);
    };
    let charts = || {
        MARKETS.iter().flat_map(|ticker| {
            LENGTHS.map(|length| BarsRequest {
                ticker,
                ..newest(length)
            })
        })
    };
    go(from);
    if held {
        charts().for_each(|ask| drop(gateway.bars(&ask)));
    }
    // Not every failure says the same.
    let reasons = [
        "HMDS query returned no data",
        "No market data permissions for CME",
    ];
    let count = || windows(&fake).len();
    let before = count();
    let mut sent = vec![before];
    for step in 1..=hours * 720 {
        go(from + step * 5_000);
        fake.options().refuse_history = Some((162, reasons[(step / 200 % 2) as usize]));
        charts().for_each(|ask| drop(gateway.bars(&ask)));
        sent.push(count());
    }
    let worst = sent.windows(121).map(|ten| ten[120] - ten[0]).max();
    [worst.unwrap(), count() - before]
}

/// Runs [`storm`] over the hours of each case and checks what it sent.
fn storms(cases: &[(i64, i64, bool)]) {
    static NOW: AtomicI64 = AtomicI64::new(0);
    for &(from, hours, held) in cases {
        let [worst, all] = storm(&NOW, || NOW.load(Ordering::SeqCst), from, hours, held);
        eprintln!("STORM {hours} h, bars held {held}: worst ten minutes {worst}, all {all}");
        // The refresh or first load of each that fails first, and thirty that follow a failure.
        assert!(worst <= 60, "{worst}");
        assert!(all as i64 <= 30 + hours * 180, "{all} in {hours} hours");
    }
}

#[test]
fn thirty_charts_that_all_fail_stay_far_below_the_pace() {
    storms(&[(MIDSESSION, 1, true)]);
}

#[test]
#[ignore = "minutes: a night, a weekend and Christmas"]
fn thirty_charts_that_all_fail_for_days() {
    /// Thursday 2026-12-24 12:00 in New York: the market closes early, and is shut the next day.
    const HOLIDAY: i64 = BREAK + 8 * 24 * HOUR - 5 * HOUR;
    storms(&[
        (BREAK - HOUR, 14, true),
        (BREAK + 2 * 24 * HOUR - HOUR, 50, true),
        (HOLIDAY, 36, true),
        (HOLIDAY, 6, false),
    ]);
}

#[test]
fn a_length_refusal_waits_for_every_count_in_the_same_window() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let read = |after: i64, count| {
        NOW.store(MIDSESSION + after, Ordering::SeqCst);
        fake.set_now((MIDSESSION + after) / 1_000);
        gateway.bars(&BarsRequest {
            count,
            ..newest(Timeframe::MINUTE_30)
        })
    };

    fake.options().refuse_history = Some((162, "Historical data duration too long"));
    let refusal = read(0, 1_004).unwrap_err();
    assert!(refusal.is_for_its_length());
    assert_eq!(read(15_000, 1_004), Err(refusal.clone()));
    fake.options().refuse_history = None;
    // A second refusal waits 30 s. Two fewer bars still ask for those same 24 days.
    assert_eq!(read(30_000, 1_002), Err(refusal));
    assert_eq!(windows(&fake).len(), 2);
    // An actually shorter request can still go first.
    assert!(!read(30_000, 900).unwrap().is_empty());
    assert!(!read(45_000, 1_002).unwrap().is_empty());
    let sent = windows(&fake);
    assert_eq!(sent.len(), 4, "{sent:?}");
    assert_ne!(sent[2], sent[1]);
    assert_eq!(sent[3], sent[1]);
}

#[test]
fn a_request_that_failed_waits_longer_each_time_and_is_one_each_time() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    const NO_DATA: &str = "HMDS query returned no data";
    const DENIED: &str = "No market data permissions for CME";
    /// An hour into the weekend.
    const SHUT: i64 = BREAK + 2 * 24 * HOUR + HOUR;
    for (from, words, waits) in [
        (MIDSESSION, NO_DATA, vec![0, 15, 45, 105, 405, 705, 1_005]),
        (MIDSESSION, DENIED, vec![0, 300, 600, 900]),
        (SHUT, NO_DATA, vec![0, 900]),
        (SHUT, DENIED, vec![0, 900]),
    ] {
        {
            let fake = program();
            let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
            let go = |at: i64| {
                NOW.store(at, Ordering::SeqCst);
                fake.set_now(at / 1_000);
            };
            go(from);
            let ask = newest(Timeframe::MINUTE_5);
            gateway.bars(&ask).unwrap();
            fake.options().refuse_history = Some((162, words));
            let mut sent = Vec::new();
            let began = from + 16 * 60_000;
            for step in 0..240 {
                go(began + step * 5_000);
                let before = fake.requests_of("refused").len();
                let _ = gateway.bars(&ask);
                let more = fake.requests_of("refused").len() - before;
                sent.extend(std::iter::repeat_n(step * 5, more));
            }
            assert_eq!(sent, waits, "{words}");
            // A person who reloads does not send it sooner than the pace allows, nor do the bars go.
            let before = fake.requests_of("refused").len();
            for _ in 0..3 {
                let since = std::time::Instant::now();
                gateway.expire_bars(MES, ask.length, since);
                let _ = gateway.bars(&ask);
            }
            assert!(fake.requests_of("refused").len() <= before + 1);
        }
    }
}

#[test]
fn bars_that_are_complete_are_not_stale_when_a_shut_market_does_not_answer() {
    static NOW: AtomicI64 = AtomicI64::new(BREAK + 90_000);
    let fake = program();
    fake.set_now(BREAK / 1_000 + 90);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    let held = gateway.bars(&ask).unwrap();
    fake.options().refuse_history = Some((162, "HMDS query returned no data"));
    NOW.store(BREAK + 50 * 60_000, Ordering::SeqCst);
    assert_eq!(told(&gateway, &ask), (Ok(held), None));
    NOW.store(BREAK + HOUR + 20_000, Ordering::SeqCst);
    assert!(told(&gateway, &ask).1.is_some(), "it has opened");
}

#[test]
fn a_failure_in_the_break_or_without_a_link_delays_nothing_after_it() {
    static NOW: AtomicI64 = AtomicI64::new(0);
    let fake = program();
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    let go = |at: i64| {
        NOW.store(at, Ordering::SeqCst);
        fake.set_now(at / 1_000);
    };
    // Read while the market still trades, so that the bars held are not complete.
    go(BREAK - 60_000);
    gateway.bars(&ask).unwrap();
    fake.options().refuse_history = Some((162, "HMDS query returned no data"));
    for step in 0..715 {
        go(BREAK + 20_000 + step * 5_000);
        gateway.bars(&ask).unwrap();
    }
    fake.options().refuse_history = None;
    let current = |from: i64| {
        (0..).map(|n| n * 1_000).find(|ms| {
            go(from + ms);
            told(&gateway, &ask).1.is_none()
        })
    };
    assert!(current(BREAK + HOUR).unwrap() <= 15_000);
    // Failures while the market is open, until it waits five minutes, and then the link is back.
    fake.options().refuse_history = Some((162, "HMDS query returned no data"));
    let from = BREAK + 2 * HOUR;
    for step in 0..60 {
        go(from + step * 5_000);
        gateway.bars(&ask).unwrap();
    }
    fake.options().refuse_history = None;
    gateway.continuous.renew();
    assert!(current(from + 300_000).unwrap() <= 15_000);
}

#[test]
fn what_the_longest_charts_ask_for_is_held_and_refreshed_with_short_reads() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    // 500 candles of 12 hours, of a month and of a year.
    for (length, count) in [
        (Timeframe::MINUTE_30, 12_024),
        (Timeframe::DAY_1, 15_531),
        (Timeframe::DAY_1, 50_000),
    ] {
        let ask = BarsRequest {
            count,
            ..newest(length)
        };
        let before = windows(&fake).len();
        for _ in 0..24 {
            NOW.fetch_add(5_000, Ordering::SeqCst);
            fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
            gateway.bars(&ask).unwrap();
        }
        let sent = windows(&fake).split_off(before);
        assert!((3..=6).contains(&sent.len()), "{sent:?}");
        assert!(!sent[1..].contains(&sent[0]), "{sent:?}");
    }
}

#[test]
fn a_refresh_without_data_is_not_the_start_of_the_history() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    gateway.bars(&ask).unwrap();
    fake.options().refuse_history = Some((162, "HMDS query returned no data"));
    NOW.fetch_add(40_000, Ordering::SeqCst);
    gateway.bars(&ask).unwrap();
    fake.options().refuse_history = None;
    // It is answered again, but waits. A page of older bars comes from the same window.
    NOW.fetch_add(5_000, Ordering::SeqCst);
    let sent = windows(&fake).len();
    let older = BarsRequest {
        count: 2_500,
        before_ms: Some(MIDSESSION - 24 * HOUR),
        ..ask
    };
    let kind = |error| local_charts_market::ibkr_error(error).kind;
    assert_eq!(
        kind(gateway.bars(&older).unwrap_err()),
        local_charts_market::error::ErrorKind::RateLimited
    );
    assert_eq!(windows(&fake).len(), sent);
    NOW.fetch_add(15_000, Ordering::SeqCst);
    assert_eq!(gateway.bars(&older).unwrap().len(), 2_500);
}

#[test]
fn a_chart_lengthened_for_a_study_loads_at_once_when_that_is_too_long() {
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let fake = program();
    fake.set_now(MIDSESSION / 1_000);
    fake.options().refuse_history = Some((162, "Time length exceed max."));
    let gateway = reader(&fake, || NOW.load(Ordering::SeqCst));
    let ask = newest(Timeframe::MINUTE_5);
    let study = BarsRequest {
        count: 20_000,
        ..ask
    };
    let refusal = gateway.bars(&study).unwrap_err();
    fake.options().refuse_history = None;
    // One bar less still sends the same 75 days. Keep its refusal while letting
    // the chart's four days through immediately.
    let same = BarsRequest {
        count: 19_999,
        ..study
    };
    assert_eq!(gateway.bars(&same), Err(refusal));
    assert_eq!(windows(&fake).len(), 1);
    // The chart asks for its own bars, the study not for the same again.
    assert_eq!(gateway.bars(&ask).unwrap().len(), 500);
    assert!(gateway.bars(&study).is_err());
    assert_eq!(windows(&fake).len(), 2);
}
