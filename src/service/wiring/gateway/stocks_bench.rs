//! What eight charts of stocks ask of the program: over open hours, quiet ones, the close and a
//! lost link, with streams that speak and with streams that send their first bars and nothing
//! more. It prints and fails on nothing.
//!
//! `cargo test -p local-charts --lib gateway::stocks_bench -- --ignored --nocapture`
use super::chart_fixture::Roll;
use crate::service::read_klines;
use local_charts_market_core::market::feed::SETTLED_POLL;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Timeframe, VenueSymbol};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

/// Wednesday 2026-12-16 in New York: 10:28:30, and the close.
const OPEN: i64 = 1_797_434_910_000;
const CLOSE: i64 = 1_797_454_800_000;
const STEP: Duration = Duration::from_secs(5);
static NOW: AtomicI64 = AtomicI64::new(0);

const CHARTS: [(&str, Timeframe, SessionMode); 8] = [
    ("QAAA", Timeframe::MINUTE_1, SessionMode::Regular),
    ("QAAA", Timeframe::MINUTE_5, SessionMode::Regular),
    ("QAAA", Timeframe::MINUTE_30, SessionMode::Regular),
    ("QAAA", Timeframe::HOUR_1, SessionMode::Regular),
    ("QAAA", Timeframe::DAY_1, SessionMode::Regular),
    ("QAAB", Timeframe::MINUTE_5, SessionMode::Extended),
    ("QAAB", Timeframe::HOUR_1, SessionMode::Regular),
    ("QAAB", Timeframe::MINUTE_15, SessionMode::Hours24),
];

/// What goes wrong, and for how many steps from which.
#[derive(Clone, Copy)]
enum Trouble {
    None,
    Drop(usize),
    /// Every stream ends with the regular session, as those of regular hours do.
    Ends,
    /// No request is answered but with a refusal.
    Outage(usize, usize),
}

fn run(name: &str, from: i64, minutes: i64, silent: bool, trouble: Trouble) {
    crate::service::cache::clear();
    let set = |now: i64| NOW.store(now, Ordering::SeqCst);
    set(from);
    let desk = Roll::with("QAAA", Some("QAAB"), || NOW.load(Ordering::SeqCst));
    {
        let mut options = desk.fake.options();
        options.around_the_clock = !matches!(trouble, Trouble::Ends);
        options.silent_updates = silent;
        options.update_every = Duration::from_millis(10);
    }
    desk.fake.set_now(from / 1_000);
    let mut due = [0_i64; CHARTS.len()];
    let (mut opened, mut failed) = (0, 0);
    let steps = minutes * 60_000 / STEP.as_millis() as i64;
    for step in 0..=steps as usize {
        if step > 0 {
            let now = NOW.fetch_add(STEP.as_millis() as i64, Ordering::SeqCst);
            desk.fake.set_now((now + STEP.as_millis() as i64) / 1_000);
            desk.pass(STEP);
            if !silent {
                std::thread::sleep(Duration::from_millis(40));
            }
        }
        match trouble {
            Trouble::Drop(at) if at == step => {
                desk.fake.disconnect_all();
                std::thread::sleep(Duration::from_millis(200));
            }
            Trouble::Outage(at, _) if at == step => {
                desk.fake.options().refuse_history = Some((162, "HMDS query returned no data"));
            }
            Trouble::Outage(at, long) if at + long == step => {
                desk.fake.options().refuse_history = None;
            }
            _ => {}
        }
        let now = NOW.load(Ordering::SeqCst);
        for (due, (ticker, length, session)) in due.iter_mut().zip(CHARTS) {
            if now < *due {
                continue;
            }
            let market = VenueSymbol::new(DataSource::Ibkr, ticker).in_session(session);
            let answer = read_klines(&market, length, 500, None);
            failed += usize::from(answer.is_err());
            let settled = answer.is_ok() && DataSource::Ibkr.bars_are_settled(ticker, session, now);
            let wait = if settled { SETTLED_POLL } else { STEP };
            *due = now + wait.as_millis() as i64;
        }
        if step == 0 {
            opened = desk.fake.requests_of("historical").len();
        }
    }
    let sent = desk.fake.requests_of("historical").len();
    let bars: usize = desk
        .fake
        .requests_of("sent-bars")
        .iter()
        .filter_map(|sent| sent.detail.parse::<usize>().ok())
        .sum();
    let streams = if silent { "silent" } else { "live" };
    eprintln!(
        "STOCKS {name} | {streams} | requests {sent}: {opened} to open, {} after | bars {bars} | failed reads {failed}",
        sent - opened,
    );
}

#[test]
#[ignore = "a measurement of a minute or more"]
fn eight_stock_charts() {
    let closing = CLOSE - 600_000;
    run("15:50-16:30, all end", closing, 40, false, Trouble::Ends);
    for silent in [false, true] {
        run("open 10 min", OPEN, 10, silent, Trouble::None);
        run(
            "close 15:50-16:30",
            CLOSE - 600_000,
            40,
            silent,
            Trouble::None,
        );
        run(
            "night 21:00-23:00",
            CLOSE + 18_000_000,
            120,
            silent,
            Trouble::None,
        );
        run(
            "weekend, 2 h",
            CLOSE + 3 * 86_400_000,
            120,
            silent,
            Trouble::None,
        );
        run("dropped once", OPEN, 10, silent, Trouble::Drop(60));
        run("refused 5 min", OPEN, 10, silent, Trouble::Outage(30, 60));
        run(
            "refused 15:55-16:05",
            CLOSE - 600_000,
            40,
            silent,
            Trouble::Outage(60, 120),
        );
    }
}
