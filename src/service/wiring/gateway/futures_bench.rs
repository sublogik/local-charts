//! What charts of continuous futures ask of the program, next to as many charts of stocks: requests,
//! the wait for the first candles and the errors, over simulated minutes on the fake Trader
//! Workstation. It prints and fails on nothing.
//!
//! `cargo test -p local-charts --lib gateway::futures_bench -- --ignored --nocapture --test-threads 1`
use super::fake_tws::FakeTws;
use super::{Connection, TwsGateway};
use local_charts_market::ports::gateway::{BarFeed, BarsRequest, Gateway, Stamp};
use local_charts_market_core::Timeframe;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

const MES: &str = "MES@CME.USD.CONTFUT.711280073";
const MNQ: &str = "MNQ@CME.USD.CONTFUT.711280074";
/// Wednesday 2026-12-16 10:31:30 in New York.
const MIDSESSION: i64 = 1_797_435_090_000;
/// The same day, 16:55.
const BEFORE_BREAK: i64 = 1_797_458_100_000;
const STEP_MS: i64 = 5_000;
static NOW: AtomicI64 = AtomicI64::new(0);

/// Each chart's length on the wire, its bars there, and how many its scripts want.
const CHARTS: [(Timeframe, usize, usize); 8] = [
    (Timeframe::MINUTE_1, 500, 5_000),
    (Timeframe::MINUTE_5, 500, 5_000),
    (Timeframe::MINUTE_15, 500, 5_000),
    (Timeframe::MINUTE_30, 1_000, 5_000),
    (Timeframe::DAY_1, 500, 1_500),
    (Timeframe::MINUTE_1, 500, 0),
    (Timeframe::MINUTE_5, 500, 0),
    (Timeframe::DAY_1, 500, 0),
];

#[derive(Clone, Copy, Default)]
struct Trouble {
    latency: Duration,
    /// Refuses one request, or drops the connection, at this step.
    refuse_at: Option<usize>,
    drop_at: Option<usize>,
}

fn run(name: &str, stocks: bool, charts: usize, from: i64, minutes: i64, trouble: Trouble) {
    let fake = FakeTws::start("127.0.0.1:0").unwrap();
    {
        let mut options = fake.options();
        options.on_globex = true;
        options.around_the_clock = true;
        options.history_latency = trouble.latency;
    }
    let set = |now: i64| {
        NOW.store(now, Ordering::SeqCst);
        fake.set_now(now / 1_000);
    };
    set(from);
    let mut gateway = TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(fake.port()),
        reserved_lines: 0,
    });
    gateway.patience.now_ms = || NOW.load(Ordering::SeqCst);
    let request = |index: usize, count: usize, before_ms: Option<i64>| BarsRequest {
        ticker: match (stocks, index < 5) {
            (true, true) => "QAAA",
            (true, false) => "QAAB",
            (false, true) => MES,
            (false, false) => MNQ,
        },
        length: CHARTS[index].0,
        feed: BarFeed::Extended,
        count,
        before_ms,
    };
    let mut first: Vec<Option<f64>> = vec![None; charts];
    let mut errors = BTreeMap::<String, usize>::new();
    let mut failed_reads = 0;
    let began = Instant::now();
    for step in 0..=(minutes * 60_000 / STEP_MS) as usize {
        set(from + step as i64 * STEP_MS);
        if trouble.refuse_at == Some(step) {
            fake.options().refuse_next = 1;
        }
        if trouble.drop_at == Some(step) {
            fake.disconnect_all();
        }
        let answers: Vec<_> = std::thread::scope(|scope| {
            let reads: Vec<_> = (0..charts)
                .map(|index| {
                    let (gateway, request) = (&gateway, &request);
                    let deep = step == 1;
                    scope.spawn(move || {
                        let answer = gateway.bars(&request(index, CHARTS[index].1, None));
                        let took = Instant::now();
                        if deep
                            && CHARTS[index].2 > 0
                            && let Ok(bars) = &answer
                            && let Some(Stamp::Instant(oldest)) = bars.first().map(|b| b.stamp)
                        {
                            let _ = gateway.bars(&request(index, CHARTS[index].2, Some(oldest)));
                        }
                        (answer, took)
                    })
                })
                .collect();
            reads.into_iter().map(|read| read.join().unwrap()).collect()
        });
        for (index, (answer, took)) in answers.into_iter().enumerate() {
            match answer {
                Ok(bars) if !bars.is_empty() => {
                    first[index].get_or_insert((took - began).as_secs_f64());
                }
                Ok(_) => failed_reads += 1,
                Err(error) => {
                    failed_reads += 1;
                    *errors.entry(format!("{error:?}")).or_default() += 1;
                }
            }
        }
    }
    let sent = fake.requests_of("historical");
    let bars: usize = fake
        .requests_of("sent-bars")
        .iter()
        .filter_map(|sent| sent.detail.parse::<usize>().ok())
        .sum();
    let first: Vec<String> = first
        .iter()
        .map(|at| at.map_or("never".into(), |at| format!("{at:.1}")))
        .collect();
    eprintln!(
        "BENCH {name} | {} x{charts} | requests {} | bars sent {bars} | first (s) {} | failed reads {failed_reads} {errors:?} | real {:.0}s",
        if stocks { "stocks" } else { "futures" },
        sent.len(),
        first.join(" "),
        began.elapsed().as_secs_f64(),
    );
}

#[test]
#[ignore = "a measurement of a minute or more"]
fn futures_next_to_stocks() {
    let calm = Trouble::default();
    for stocks in [true, false] {
        run("open 10 min", stocks, 1, MIDSESSION, 10, calm);
        run("open 10 min", stocks, 8, MIDSESSION, 10, calm);
        let refused = Trouble {
            refuse_at: Some(30),
            ..calm
        };
        run("one refusal", stocks, 8, MIDSESSION, 10, refused);
        let dropped = Trouble {
            drop_at: Some(30),
            ..calm
        };
        run("dropped once", stocks, 8, MIDSESSION, 10, dropped);
        run("break 16:55-18:05", stocks, 8, BEFORE_BREAK, 70, calm);
    }
}

#[test]
#[ignore = "a measurement of a minute or more"]
fn futures_next_to_stocks_on_a_slow_program() {
    for seconds in [3, 20] {
        for stocks in [true, false] {
            let slow = Trouble {
                latency: Duration::from_secs(seconds),
                ..Trouble::default()
            };
            run(
                &format!("{seconds} s an answer"),
                stocks,
                8,
                MIDSESSION,
                0,
                slow,
            );
        }
    }
}
