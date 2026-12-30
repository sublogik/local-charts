//! A whole week of thirty charts of continuous futures next to twenty of stocks, on the fake Trader
//! Workstation and a clock of the test's own. Each chart asks every five seconds, as the app does,
//! wherever something happens; in between the clock goes on by five minutes. The program is away
//! once, and refuses all history another time.
//!
//! `cargo test -p local-charts --lib gateway::futures_week -- --ignored --nocapture`
use super::fake_tws::FakeTws;
use super::{Connection, RETRY_AFTER, TwsGateway};
use local_charts_market::ports::gateway::{Bar, BarFeed, BarsRequest, Gateway};
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::{DataSource, Timeframe};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const POLL: i64 = 5 * SECOND;
/// Sunday 2026-12-13 18:00 in New York.
const OPENS: i64 = 1_797_202_800_000;
/// Every chart's candles, and what it asks for: 500 of 12 hours are 12 024 of 30 minutes.
const LENGTHS: [(Timeframe, usize); 5] = [
    (Timeframe::MINUTE_1, 500),
    (Timeframe::MINUTE_5, 500),
    (Timeframe::MINUTE_15, 500),
    (Timeframe::MINUTE_30, 12_024),
    (Timeframe::DAY_1, 500),
];
static NOW: AtomicI64 = AtomicI64::new(0);

struct Chart {
    ticker: String,
    length: Timeframe,
    count: usize,
    /// Since when it has shown no current candles.
    behind: Option<i64>,
}

impl Chart {
    fn ask(&self) -> BarsRequest<'_> {
        BarsRequest {
            ticker: &self.ticker,
            length: self.length,
            feed: BarFeed::Extended,
            count: self.count,
            before_ms: None,
        }
    }
}

struct Desk {
    fake: FakeTws,
    gateway: TwsGateway,
    charts: Vec<Chart>,
    stocks: usize,
    /// How much of the program's log was read.
    read: usize,
    /// When each request for a future went out last.
    last: HashMap<String, i64>,
    recent: [VecDeque<i64>; 2],
    /// Requests of futures and of stocks: all, and the most in ten minutes.
    sent: [usize; 2],
    worst: [usize; 2],
    /// The longest any future's chart had no current candles in this phase, and how many had not at
    /// its end.
    longest: i64,
    repeats: Vec<String>,
}

fn start(address: &str) -> FakeTws {
    let fake = loop {
        match FakeTws::start(address) {
            Ok(fake) => break fake,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
    };
    let mut options = fake.options();
    options.on_globex = true;
    options.around_the_clock = true;
    drop(options);
    fake
}

fn reader(fake: &FakeTws) -> TwsGateway {
    let mut gateway = TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(fake.port()),
        reserved_lines: 0,
    });
    gateway.patience.now_ms = || NOW.load(Ordering::SeqCst);
    drop(gateway.meter.pace.unpaced());
    gateway
}

impl Desk {
    fn new(futures: usize, stocks: usize) -> Self {
        let fake = start("127.0.0.1:0");
        let letter = |n: usize| char::from(b'A' + n as u8);
        let real = [
            "MES@CME.USD.CONTFUT.711280073",
            "MNQ@CME.USD.CONTFUT.711280074",
            "FDXM@EUREX.EUR.CONTFUT.711280075",
            "MCL@NYMEX.USD.CONTFUT.711280076",
            "MGC@COMEX.USD.CONTFUT.711280077",
        ];
        let others = (0..25).map(|n| format!("ZQ{}@CME.USD.CONTFUT.{}", letter(n), 9_200_000 + n));
        let names = real.into_iter().map(str::to_owned).chain(others);
        let chart = |(n, ticker): (usize, String)| Chart {
            ticker,
            length: LENGTHS[n % LENGTHS.len()].0,
            count: LENGTHS[n % LENGTHS.len()].1,
            behind: None,
        };
        let shares = (0..stocks).map(|n| format!("QAA{}", letter(n)));
        let mut charts: Vec<_> = names.take(futures).enumerate().map(chart).collect();
        charts.extend(shares.map(|ticker| Chart {
            ticker,
            length: Timeframe::MINUTE_5,
            count: 500,
            behind: None,
        }));
        Self {
            gateway: reader(&fake),
            fake,
            charts,
            stocks,
            read: 0,
            last: HashMap::new(),
            recent: Default::default(),
            sent: [0; 2],
            worst: [0; 2],
            longest: 0,
            repeats: Vec::new(),
        }
    }

    fn go(&self, to: i64) {
        NOW.store(to, Ordering::SeqCst);
        self.fake.set_now(to / SECOND);
    }

    /// Takes in what the program was asked at `now`.
    fn count(&mut self, now: i64) {
        let new = self.fake.requests_after(self.read);
        self.read += new.len();
        for request in new.iter().filter(|new| new.kind == "historical") {
            let stock = usize::from(request.detail.starts_with("QAA"));
            self.sent[stock] += 1;
            let recent = &mut self.recent[stock];
            recent.push_back(now);
            while recent.front().is_some_and(|at| now - at >= 10 * MINUTE) {
                recent.pop_front();
            }
            self.worst[stock] = self.worst[stock].max(recent.len());
            if stock == 0
                && let Some(before) = self.last.insert(request.detail.clone(), now)
                && now - before < 15 * SECOND
            {
                self.repeats
                    .push(format!("{} after {} ms", request.detail, now - before));
            }
        }
    }

    /// Every chart asks once at `now`.
    fn poll(&mut self, now: i64) {
        self.go(now);
        let futures = self.charts.len() - self.stocks;
        for index in 0..self.charts.len() {
            let chart = &self.charts[index];
            let (answer, served) =
                crate::service::served::collect(|| self.gateway.bars(&chart.ask()));
            if index >= futures {
                continue;
            }
            let current = answer.is_ok() && !served.stale;
            if let Ok(bars) = &answer
                && current
            {
                // What is told to be current is, but for the time between two refreshes, and sooner
                // after the open.
                let grid = DataSource::Ibkr.market_grid(&chart.ticker);
                // Eurex's hours are not known to the app.
                let just_open =
                    !Grid::Globex.trades_at(now - 40 * SECOND) && !chart.ticker.contains("EUREX");
                let then = now - if just_open { 20 } else { 40 } * SECOND;
                let newest = bars.last().and_then(|bar| bar.stamp.open_ms(grid)).unwrap();
                assert!(
                    !Grid::Globex.trades_at(then)
                        || newest >= grid.bucket_start_ms(chart.length, then),
                    "{} {:?} at {now}: {newest}",
                    chart.ticker,
                    chart.length
                );
            }
            let chart = &mut self.charts[index];
            if current {
                chart.behind = None;
            } else {
                let since = *chart.behind.get_or_insert(now);
                self.longest = self.longest.max(now - since);
            }
        }
        self.count(now);
    }

    /// Goes on to `to`, asking every `step`.
    fn run(&mut self, to: i64, step: i64) {
        let mut now = NOW.load(Ordering::SeqCst);
        while now < to {
            now = (now + step).min(to);
            self.poll(now);
        }
    }

    /// How long after `from` every future's chart is current again.
    fn recovers(&mut self, from: i64) -> i64 {
        let futures = self.charts.len() - self.stocks;
        let mut now = from;
        loop {
            self.poll(now);
            if self.charts[..futures].iter().all(|c| c.behind.is_none()) {
                return now - from;
            }
            if now - from >= HOUR {
                let behind = self.charts[..futures].iter().filter(|c| c.behind.is_some());
                let why: Vec<_> = behind
                    .map(|c| (&c.ticker, self.gateway.bars(&c.ask()).err()))
                    .collect();
                panic!("charts stay behind at {now}: {why:?}");
            }
            now += POLL;
        }
    }

    /// Compares every candle of the futures with a whole read by a connection of its own, and tells
    /// how the phase went.
    fn compare(&mut self, phase: &str) {
        // Each is refreshed at the time of the comparison.
        let now = NOW.load(Ordering::SeqCst) + 45 * SECOND;
        self.poll(now);
        let futures = self.charts.len() - self.stocks;
        let whole = reader(&self.fake);
        let mut candles = 0;
        for chart in &self.charts[..futures] {
            let held: Vec<Bar> = self.gateway.bars(&chart.ask()).unwrap();
            let fresh = whole.bars(&chart.ask()).unwrap();
            assert!(
                held == fresh,
                "{phase}: {} {:?}",
                chart.ticker,
                chart.length
            );
            candles += fresh.len();
        }
        self.read = self.fake.requests().len();
        eprintln!(
            "WEEK {phase}: {candles} candles the same | futures {} requests, worst ten minutes {} | \
             stocks {}, {} | longest without current candles {} s",
            self.sent[0],
            self.worst[0],
            self.sent[1],
            self.worst[1],
            self.longest / SECOND,
        );
        self.longest = 0;
    }
}

/// `days` of the week from Sunday's open.
fn week(futures: usize, stocks: usize, days: i64) -> Desk {
    let began = Instant::now();
    let mut desk = Desk::new(futures, stocks);
    // Opened a quarter of an hour before the market is.
    desk.poll(OPENS - 15 * MINUTE);
    desk.run(OPENS, POLL);
    let opened = desk.recovers(OPENS);
    assert!(opened <= 20 * SECOND, "{opened}");
    desk.run(OPENS + 30 * MINUTE, POLL);
    desk.compare("Sunday's open");
    for day in 0..days {
        let open = OPENS + day * DAY;
        if day == 0 {
            // The program is closed for six minutes.
            let at = open + 16 * HOUR;
            desk.run(at, 5 * MINUTE);
            desk.run(at + 10 * MINUTE, POLL);
            let address = desk.fake.address().to_string();
            desk.fake.stop();
            for step in 1..=72 {
                desk.poll(at + 10 * MINUTE + step * POLL);
            }
            desk.count(at + 16 * MINUTE);
            desk.fake = start(&address);
            desk.read = 0;
            std::thread::sleep(RETRY_AFTER);
            let back = desk.recovers(at + 16 * MINUTE + POLL);
            eprintln!(
                "WEEK all current {} s after the program is back",
                back / SECOND
            );
            assert!(back <= 20 * SECOND, "{back}");
            desk.run(at + 40 * MINUTE, POLL);
            desk.compare("the program was away");
        }
        if day == 3 {
            // It answers no request for history for eight minutes.
            let at = open + 16 * HOUR;
            desk.run(at, 5 * MINUTE);
            desk.run(at + 10 * MINUTE, POLL);
            desk.fake.options().refuse_history = Some((162, "HMDS query returned no data"));
            desk.run(at + 18 * MINUTE, POLL);
            desk.fake.options().refuse_history = None;
            let back = desk.recovers(at + 18 * MINUTE + POLL);
            eprintln!(
                "WEEK all current {} s after it answers again",
                back / SECOND
            );
            desk.run(at + 50 * MINUTE, POLL);
            desk.compare("it refused everything");
        }
        let close = open + 23 * HOUR;
        desk.run(close - 10 * MINUTE, 5 * MINUTE);
        desk.run(close + 10 * MINUTE, POLL);
        desk.compare("the close");
        let next = if day == 4 { open + 3 * DAY } else { open + DAY };
        desk.run(next - 15 * MINUTE, 5 * MINUTE);
        desk.run(next, POLL);
        desk.longest = 0;
        let opened = desk.recovers(next + POLL) + POLL;
        eprintln!("WEEK all current {} s after the open", opened / SECOND);
        assert!(opened <= 20 * SECOND, "{opened}");
        desk.run(next + 20 * MINUTE, POLL);
        desk.compare("the open");
    }
    assert_eq!(desk.repeats, Vec::<String>::new());
    eprintln!("WEEK took {:.0} s", began.elapsed().as_secs_f64());
    desk
}

#[test]
#[ignore = "many minutes"]
fn thirty_futures_and_twenty_stocks_through_a_week() {
    let desk = week(30, 20, 5);
    // A chart that is well asks twice a minute, and at each new bar.
    assert!(desk.worst[0] <= 30 * 30, "{}", desk.worst[0]);
}

#[test]
fn a_future_through_a_day_without_the_program_for_a_while() {
    let desk = week(1, 0, 1);
    assert!(desk.worst[0] <= 40, "{}", desk.worst[0]);
}
