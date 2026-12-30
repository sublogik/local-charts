//! The desk against a market that is only in memory, and what the end-to-end tests share of it.

use super::source::{Heard, Lane, Source};
use super::*;
use crate::link::wire::phone::Have;
use crate::service::ibkr::{ChartLink, Listed, LiveFeed, LivePrice};
use local_charts_market_core::{Timeframe, VenueSymbol};
use std::collections::HashSet;
use std::sync::RwLock;
use std::sync::atomic::{AtomicI64, AtomicUsize};

pub(in crate::link) const MINUTE: i64 = 60_000;
/// Wednesday 2026-12-16 10:31 in New York.
pub(in crate::link) const NOW: i64 = 1_797_435_060_000;
/// Trades around the clock, in minutes cut on UTC.
pub(in crate::link) const COIN: &str = "BTC@PAXOS.USD.CRYPTO.479624278";

pub(in crate::link) fn candle(open_time: i64, close: f64) -> Kline {
    Kline {
        open_time,
        close_time: open_time + MINUTE - 1,
        open: close,
        high: close + 1.0,
        low: close - 1.0,
        close,
        volume: 10.0,
    }
}

/// `count` minutes up to the one that holds [`NOW`].
pub(in crate::link) fn minutes(count: i64) -> Vec<Kline> {
    let last = NOW - NOW.rem_euclid(MINUTE);
    (0..count)
        .map(|back| candle(last - (count - 1 - back) * MINUTE, 100.0 + back as f64))
        .collect()
}

/// What the market holds and does.
pub(in crate::link) struct Market {
    pub candles: Vec<Kline>,
    pub first: Option<Vec<Kline>>,
    pub fails: Option<ErrorKind>,
    pub search: Result<Vec<SearchResult>, ErrorKind>,
    /// What the program says every market is.
    pub listed: Option<Listed>,
    pub heard: Heard,
    pub state: Option<GatewayStatus>,
    pub room: usize,
    pub restored: Option<Instant>,
    /// Whether the exchange is open.
    pub open: Option<bool>,
    /// From when on it is shut.
    pub closes: Option<i64>,
    /// Requests for candles that need not wait.
    pub history: usize,
    /// The markets a read has opened a stream for, where a test counts them against `room`.
    pub streams: Option<HashSet<String>>,
    /// The `restored` each read was given.
    pub given: Vec<Option<Instant>>,
}

type Job = Box<dyn FnOnce() + Send>;

pub(in crate::link) struct FakeMarket {
    pub market: Mutex<Market>,
    pub now: AtomicI64,
    pub reads: AtomicUsize,
    pub hears: AtomicUsize,
    /// While held, no read is answered.
    pub gate: RwLock<()>,
    /// While `Some`, jobs wait here for a worker.
    pub queued: Mutex<Option<Vec<Job>>>,
    pub wakes: Mutex<HashMap<u64, Notify>>,
}

impl FakeMarket {
    pub(in crate::link) fn new(candles: Vec<Kline>) -> Arc<Self> {
        Arc::new(Self {
            market: Mutex::new(Market {
                candles,
                first: None,
                fails: None,
                search: Ok(Vec::new()),
                listed: None,
                heard: Heard::default(),
                state: Some(GatewayStatus::Connected),
                room: 40,
                restored: None,
                open: Some(true),
                closes: None,
                history: 12,
                streams: None,
                given: Vec::new(),
            }),
            now: AtomicI64::new(NOW),
            reads: AtomicUsize::new(0),
            hears: AtomicUsize::new(0),
            gate: RwLock::default(),
            queued: Mutex::new(None),
            wakes: Mutex::default(),
        })
    }

    pub(in crate::link) fn set(&self, change: impl FnOnce(&mut Market)) {
        change(&mut lock(&self.market));
    }

    pub(in crate::link) fn with<T>(&self, read: impl FnOnce(&Market) -> T) -> T {
        read(&lock(&self.market))
    }

    /// A price arrives now.
    pub(in crate::link) fn price(&self, price: f64) {
        let at_ms = self.now.load(Ordering::SeqCst);
        self.set(|market| {
            market.heard = Heard {
                feed: LiveFeed {
                    price: Some(LivePrice { price, at_ms }),
                    delayed: false,
                    taken: false,
                },
                bars_ms: None,
            };
        });
        for wake in lock(&self.wakes).values() {
            wake.notify();
        }
    }

    fn answer(&self, candles: Vec<Kline>) -> Result<Vec<Kline>, ProviderError> {
        drop(self.gate.read());
        match lock(&self.market).fails.clone() {
            Some(kind) => Err(ProviderError::new(DataSource::Ibkr, kind)),
            None => Ok(candles),
        }
    }
}

impl Source for FakeMarket {
    fn latest(
        &self,
        symbol: &VenueSymbol,
        timeframe: Timeframe,
        restored: Option<Instant>,
    ) -> Result<Reading, ProviderError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.set(|market| {
            market.given.push(restored);
            if let Some(streams) = &mut market.streams {
                streams.insert(symbol.as_str().to_owned());
            }
        });
        drop(self.gate.read());
        if symbol.as_str() == crate::service::chart_fixture::LEFT_OVER
            && self.reads.load(Ordering::SeqCst) == 2
        {
            // Only this request takes the real phone adapter. Its test fixture
            // answers before venue selection, without any connection.
            return super::source::Desktop.latest(symbol, timeframe, restored);
        }
        let held = lock(&self.market).candles.clone();
        self.answer(held[held.len().saturating_sub(500)..].to_vec())
            .map(Into::into)
    }

    fn first(&self, _: &VenueSymbol, _: Timeframe) -> Option<Result<Vec<Kline>, ProviderError>> {
        lock(&self.market).first.clone().map(Ok)
    }

    fn older(
        &self,
        _: &VenueSymbol,
        _: Timeframe,
        end_ms: i64,
    ) -> Result<Vec<Kline>, ProviderError> {
        let mut held = lock(&self.market).candles.clone();
        held.retain(|candle| candle.open_time < end_ms);
        self.answer(held[held.len().saturating_sub(1_000)..].to_vec())
    }

    fn search(&self, _: &str) -> Result<Vec<SearchResult>, ProviderError> {
        drop(self.gate.read());
        lock(&self.market)
            .search
            .clone()
            .map_err(|kind| ProviderError::new(DataSource::Ibkr, kind))
    }

    fn listed(&self, _: &VenueSymbol) -> Option<Listed> {
        lock(&self.market).listed.clone()
    }

    fn known_name(&self, _: &VenueSymbol) -> Option<String> {
        None
    }

    fn search_delay(&self) -> Duration {
        Duration::ZERO
    }

    fn pages_back(&self, _: Timeframe) -> bool {
        true
    }

    fn hear(&self, _: &VenueSymbol, _: Timeframe, reader: u64, wake: &Notify) -> Heard {
        // As the Gateway's lines do: the first handle a reader came with is the one that is woken.
        lock(&self.wakes)
            .entry(reader)
            .or_insert_with(|| wake.clone());
        self.hears.fetch_add(1, Ordering::SeqCst);
        lock(&self.market).heard
    }

    fn link(&self, _: &Notify) -> ChartLink {
        ChartLink {
            offline: false,
            restored: lock(&self.market).restored,
            ..Default::default()
        }
    }

    fn state(&self) -> Option<GatewayStatus> {
        lock(&self.market).state
    }

    fn room(&self) -> usize {
        let market = lock(&self.market);
        let streams = market.streams.as_ref().map_or(0, HashSet::len);
        market.room.saturating_sub(streams)
    }

    fn history_room(&self) -> usize {
        lock(&self.market).history
    }

    fn is_trading(&self, _: &VenueSymbol, at_ms: i64) -> Option<bool> {
        let market = lock(&self.market);
        if market.closes.is_some_and(|closes| at_ms >= closes) {
            return Some(false);
        }
        market.open
    }

    fn run(&self, lane: Lane, _: &str, job: Job) {
        if lane == Lane::Listed {
            return drop(std::thread::spawn(job));
        }
        match lock(&self.queued).as_mut() {
            Some(queued) => queued.push(job),
            None => drop(std::thread::spawn(job)),
        }
    }

    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
}

/// The desk's own steps, one at a time and at times the test says.
struct Steps {
    source: Arc<FakeMarket>,
    desk: Desk,
    bench: Bench,
    now: Instant,
}

impl Steps {
    fn new(source: Arc<FakeMarket>) -> Self {
        let (wake, _) = mpsc::sync_channel(1);
        let desk = Desk {
            shared: Arc::new(Shared {
                asked: Mutex::default(),
                status: watch::Sender::new(Status::default()),
                stopped: AtomicBool::new(false),
                read_again: AtomicBool::new(false),
            }),
            source: source.clone(),
            wake: Wake(wake),
        };
        let bench = Bench::new(source.clone(), Arc::clone(&desk.shared), desk.wake.clone());
        Self {
            source,
            desk,
            bench,
            now: Instant::now(),
        }
    }

    fn open(&self, symbol: &str) -> Arc<Interest> {
        self.desk.subscribe(
            Key::wanted(symbol, Timeframe::MINUTE_1, SessionMode::Regular).unwrap(),
            Arc::default(),
        )
    }

    /// Looks, and once more for what the reads it began have found.
    fn step(&mut self, after: Duration) {
        self.now += after;
        self.bench.look(self.now);
        let begun = Instant::now();
        while self.bench.followed.iter().any(|held| held.reading)
            && self.source.gate.try_read().is_ok()
        {
            assert!(begun.elapsed() < Duration::from_secs(10), "a read ends");
            std::thread::sleep(Duration::from_millis(1));
            self.bench.look(self.now);
        }
    }
}

fn feed(interest: &Interest) -> Feed {
    lock(&interest.series).feed()
}

fn sent(interest: &Interest, have: Option<&Have>) -> (ToPhone, Have) {
    lock(&interest.series).since(1, have).expect("candles")
}

fn last_close(interest: &Interest) -> f64 {
    match sent(interest, None).0 {
        ToPhone::Snapshot { candles, .. } => candles.last().unwrap().4,
        other => panic!("{other:?}"),
    }
}

const SOON: Duration = Duration::from_millis(100);

fn coin(number: usize) -> String {
    format!("C{number}@PAXOS.USD.CRYPTO.{}", number + 1)
}

/// Prices that belong to no candle that is shown move nothing, so they do not make it live: hours
/// after the close, or a stream of bars that has stopped while the price goes on.
#[test]
fn a_price_that_reaches_no_candle_does_not_make_it_live() {
    for open in [Some(false), Some(true)] {
        let mut stopped = minutes(500);
        for candle in &mut stopped {
            candle.open_time -= 60 * MINUTE;
        }
        let market = FakeMarket::new(stopped);
        market.set(|market| market.open = open);
        let mut steps = Steps::new(market.clone());
        let chart = steps.open(COIN);
        steps.step(SOON);
        market.price(900.0);
        steps.step(SOON);
        let said = feed(&chart);
        assert_eq!(
            (said.state, said.last),
            (FeedState::Quiet, None),
            "{open:?}"
        );
        assert_ne!(last_close(&chart), 900.0);
    }
}

/// A closed market is not live, whatever still arrives for it.
#[test]
fn a_closed_market_is_never_live() {
    let market = FakeMarket::new(minutes(500));
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(COIN);
    market.set(|market| market.open = Some(false));
    steps.step(SOON);
    market.price(900.0);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Quiet);
}

/// Candles from before the phone left, or before the connection was lost, are not live until they have
/// been read again, however fresh the price is.
#[test]
fn old_candles_are_not_live_until_they_are_read_again() {
    for reopened in [true, false] {
        let market = FakeMarket::new(minutes(500));
        let mut steps = Steps::new(market.clone());
        let mut chart = steps.open(COIN);
        steps.step(SOON);
        market.price(900.0);
        steps.step(SOON);
        assert_eq!(feed(&chart).state, FeedState::Live);
        let held = market.gate.write().unwrap();
        if reopened {
            drop(chart);
            steps.bench.look(steps.now);
            chart = steps.open(COIN);
        } else {
            let at = steps.now + SOON;
            market.set(|market| market.restored = Some(at));
        }
        for _ in 0..3 {
            steps.step(SOON);
            assert_eq!(feed(&chart).state, FeedState::Quiet, "{reopened}");
        }
        drop(held);
        steps.step(SOON);
        assert_eq!(feed(&chart).state, FeedState::Live, "{reopened}");
    }
}

/// Streams that have not opened yet take room too: eight charts at once must not push out the
/// desktop's.
#[test]
fn charts_opened_at_once_leave_the_desktop_its_room() {
    let market = FakeMarket::new(minutes(50));
    market.set(|market| {
        market.streams = Some(HashSet::new());
        market.room = SPARE_ROOM + 2;
    });
    let mut steps = Steps::new(market.clone());
    let charts: Vec<_> = (0..8).map(|number| steps.open(&coin(number))).collect();
    for _ in 0..20 {
        steps.step(SOON * 20);
    }
    let room = market.room();
    assert_eq!(
        room,
        SPARE_ROOM - 1,
        "as much as one chart after another leaves"
    );
    assert!(
        charts
            .iter()
            .any(|chart| feed(chart).code == Some(Code::Busy))
    );
}

#[test]
fn a_continuous_roll_at_the_same_prices_discards_the_old_volume_history() {
    let all = minutes(520);
    let market = FakeMarket::new(all[..500].to_vec());
    let mut steps = Steps::new(market.clone());
    let chart = steps.open("MES@CME.USD.CONTFUT.1");
    steps.step(SOON);
    // The desk has 20 more candles than the newest page returns.
    market.set(|market| market.candles = all);
    steps.step(REFRESH);
    let (before, have) = sent(&chart, None);
    assert!(matches!(before, ToPhone::Snapshot { candles, .. } if candles.len() == 520));

    // Every settled volume was restated even though the two contracts traded
    // at the same prices. Only the 500 newly read candles can be retained.
    market.set(|market| {
        for bar in &mut market.candles {
            bar.volume *= 2.0;
        }
    });
    steps.step(REFRESH);
    let ToPhone::Snapshot { reset, candles, .. } = sent(&chart, Some(&have)).0 else {
        panic!("the phone kept the previous contract's older candles");
    };
    assert!(reset);
    assert_eq!(candles.len(), 500);
    assert!(candles.iter().all(|bar| bar.5 == Some(20.0)));
}

/// A split rewrites every candle there is. None from before it may stay beside the new ones.
#[test]
fn rewritten_candles_replace_all_that_was_held() {
    let market = FakeMarket::new(minutes(500));
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(COIN);
    steps.step(SOON);
    let last = market.with(|market| market.candles.last().unwrap().open_time);
    market.set(|market| {
        let more = (1..=20).map(|index| candle(last + index * MINUTE, 50.0));
        market.candles.extend(more);
    });
    steps.step(REFRESH);
    let (_, have) = sent(&chart, None);
    let halved = |market: &mut Market| {
        for candle in &mut market.candles {
            for price in [
                &mut candle.open,
                &mut candle.high,
                &mut candle.low,
                &mut candle.close,
            ] {
                *price *= 0.5;
            }
        }
    };
    market.set(halved);
    steps.step(REFRESH);
    match sent(&chart, Some(&have)).0 {
        ToPhone::Snapshot { reset, candles, .. } => {
            assert!(reset);
            let truth = market.with(|market| market.candles.clone());
            let oldest = truth.iter().find(|held| held.open_time == candles[0].0);
            assert_eq!(oldest.unwrap().close, candles[0].4);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_clock_that_is_set_back_does_not_keep_a_chart_quiet() {
    let market = FakeMarket::new(minutes(500));
    market.now.store(NOW + 50_000, Ordering::SeqCst);
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(COIN);
    steps.step(SOON);
    market.price(900.0);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Live);
    market.now.store(NOW + 10_000, Ordering::SeqCst);
    market.price(901.0);
    steps.step(SOON);
    let said = feed(&chart);
    assert_eq!(
        (said.state, said.last),
        (FeedState::Live, Some(NOW + 10_000))
    );
}

/// The phone comes back while the read it had asked for still waits for a worker.
#[test]
fn a_read_nobody_waited_for_is_no_failure() {
    let market = FakeMarket::new(minutes(500));
    *lock(&market.queued) = Some(Vec::new());
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(COIN);
    steps.bench.look(steps.now);
    drop(chart);
    let chart = steps.open(COIN);
    let jobs = lock(&market.queued).take().unwrap();
    assert_eq!(jobs.len(), 1);
    for job in jobs {
        job();
    }
    steps.bench.look(steps.now);
    assert_eq!(feed(&chart).state, FeedState::Loading);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Quiet);
    assert!(!lock(&chart.series).is_empty());
}

/// The link turned off and on again: the line of the price still knows the desk that ended.
#[test]
fn a_new_desk_is_woken_by_a_price() {
    let market = FakeMarket::new(minutes(500));
    let mut before = Steps::new(market.clone());
    let _shown = before.open(COIN);
    before.step(SOON);
    drop(before);
    let (wake, woken) = mpsc::sync_channel(1);
    let mut after = Steps::new(market.clone());
    after.bench.notify = Notify::new(move || {
        let _ = wake.try_send(());
    });
    let _shown = after.open(COIN);
    after.step(SOON);
    market.price(900.0);
    assert!(woken.try_recv().is_ok());
}

/// The desktop opens a layout: what it may still ask of the program at once is not spent by a phone.
#[test]
fn a_phones_new_charts_leave_the_desktop_requests_to_send() {
    let market = FakeMarket::new(minutes(500));
    let mut steps = Steps::new(market.clone());
    let first = steps.open(COIN);
    steps.step(SOON);
    market.set(|market| market.history = SPARE_HISTORY);
    let second = steps.open(&coin(1));
    steps.step(REFRESH);
    // The one that is kept goes on; the new one waits.
    assert_eq!(market.reads.load(Ordering::SeqCst), 2);
    assert_eq!(feed(&second).state, FeedState::Loading);
    market.set(|market| market.history = SPARE_HISTORY + 1);
    steps.step(SOON);
    assert!(!lock(&second.series).is_empty());
    drop(first);
}

/// After sleep every chart is read past the caches, those that wait for their turn too.
#[test]
fn every_chart_is_read_afresh_after_sleep() {
    let market = FakeMarket::new(minutes(50));
    let mut steps = Steps::new(market.clone());
    let begun = steps.now;
    market.set(|market| market.restored = Some(begun));
    let _charts: Vec<_> = (0..5).map(|number| steps.open(&coin(number))).collect();
    for _ in 0..8 {
        steps.step(SOON);
    }
    market.set(|market| market.given.clear());
    steps.desk.read_again();
    for _ in 0..8 {
        steps.step(SOON);
    }
    let given = market.with(|market| market.given.clone());
    assert_eq!(given.len(), 5);
    assert!(given.iter().all(Option::is_some), "{given:?}");
}

#[test]
fn only_what_arrives_is_live() {
    let market = FakeMarket::new(minutes(500));
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(COIN);
    assert_eq!(feed(&chart).state, FeedState::Loading);
    steps.step(SOON);
    // The candles that open a request came at once and say nothing about now.
    assert_eq!(
        (feed(&chart).state, feed(&chart).last),
        (FeedState::Quiet, None)
    );

    market.price(900.0);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Live);
    assert_eq!(last_close(&chart), 900.0);
    market.now.fetch_add(61_000, Ordering::SeqCst);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Quiet);
    assert_eq!(feed(&chart).last, Some(NOW));

    // The bar the next price belongs to opens.
    market.set(|market| market.candles.push(candle(NOW + MINUTE, 900.0)));
    steps.step(REFRESH);
    market.price(901.0);
    market.set(|market| market.state = Some(GatewayStatus::SignedOut));
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Gateway);
    // While it is connected to, what was known stands.
    market.set(|market| market.state = None);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Gateway);
    market.set(|market| market.state = Some(GatewayStatus::Connected));
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Live);

    market.set(|market| market.heard.feed.taken = true);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Taken);
    market.set(|market| {
        market.heard.feed.taken = false;
        market.heard.feed.delayed = true;
    });
    steps.step(SOON);
    let late = feed(&chart);
    assert_eq!((late.state, late.delay_s), (FeedState::Delayed, Some(900)));
}

#[test]
fn a_price_cannot_certify_a_continuous_window_the_gateway_could_not_refresh() {
    let market = FakeMarket::new(minutes(10));
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(crate::service::chart_fixture::LEFT_OVER);
    steps.step(SOON);
    market.price(110.0);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Live);

    // The link returned. Its refresh serves the old window, marked stale.
    market.now.store(NOW + 45_000, Ordering::SeqCst);
    market.set(|market| market.restored = Some(steps.now + SOON));
    steps.step(SOON);
    assert!(market.with(|market| market.given.last().unwrap().is_some()));
    // A new front-contract price does belong in this minute, but cannot
    // establish that no earlier trades were missed.
    market.price(111.0);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Quiet);
    assert!(!steps.bench.followed[0].current);
    assert_eq!(steps.bench.followed[0].read_ms, Some(NOW + 10_000));
    assert!(steps.bench.followed[0].restored.is_some());
    assert!(!steps.bench.followed[0].held.is_empty());

    // An ordinary successful read makes the chart current again.
    market.set(|market| market.restored = None);
    steps.step(LONGEST_RETRY);
    assert_eq!(feed(&chart).state, FeedState::Live);
    assert!(steps.bench.followed[0].restored.is_none());
}

/// The program sends the bars of a market the account gets late when it is asked, and then nothing: no
/// price and no update. Its age is that of the candles that were read.
#[test]
fn a_late_market_is_delayed_only_while_its_candles_go_on() {
    const LATE: i64 = 15 * MINUTE;
    let candles = |until: i64| {
        let mut candles = minutes(500);
        for candle in &mut candles {
            candle.open_time += until - NOW;
            candle.close_time += until - NOW;
        }
        candles
    };
    let market = FakeMarket::new(candles(NOW - LATE));
    market.set(|market| market.heard.feed.delayed = true);
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(COIN);
    steps.step(SOON);
    steps.step(SOON);
    let said = |state, last| Feed {
        state,
        last: Some(last),
        open: Some(true),
        delay_s: Some(900),
        ..Feed::default()
    };
    assert_eq!(feed(&chart), said(FeedState::Delayed, NOW));

    // It is asked again each minute. Between two answers it has not stopped.
    let mut now = NOW;
    for _ in 0..3 {
        now += 90_000;
        market.now.store(now, Ordering::SeqCst);
        steps.step(SOON);
        assert_eq!(feed(&chart).state, FeedState::Delayed);
        let until = now - now.rem_euclid(MINUTE) - LATE;
        market.set(|market| market.candles = candles(until));
        steps.step(REFRESH);
        steps.step(SOON);
        assert_eq!(feed(&chart), said(FeedState::Delayed, now));
    }

    // No new candle comes though the market is open: old is not delayed.
    let last = now;
    market.now.store(last + 3 * 3_600_000, Ordering::SeqCst);
    steps.step(REFRESH);
    assert_eq!(feed(&chart), said(FeedState::Quiet, last));

    // The last quarter of an hour comes after the exchange has closed.
    now = last + 3 * 3_600_000;
    market.set(|market| {
        market.candles = candles(now - now.rem_euclid(MINUTE) - LATE);
        market.closes = Some(now - 5 * MINUTE);
    });
    steps.step(REFRESH);
    steps.step(SOON);
    let shut = |state, last| Feed {
        open: Some(false),
        ..said(state, last)
    };
    assert_eq!(feed(&chart), shut(FeedState::Delayed, now));
    let last = now;
    now += 12 * MINUTE;
    market.now.store(now, Ordering::SeqCst);
    // Read once more, with another volume: nothing traded.
    market.set(|market| market.candles.last_mut().unwrap().volume += 1.0);
    steps.step(REFRESH);
    steps.step(SOON);
    assert_eq!(feed(&chart), shut(FeedState::Quiet, last));

    // One that is opened while the market is open, but whose candles ended long ago, is as old as they are.
    let market = FakeMarket::new(candles(NOW - 5 * LATE));
    market.set(|market| market.heard.feed.delayed = true);
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(COIN);
    steps.step(SOON);
    steps.step(SOON);
    let ended = NOW - 5 * LATE + MINUTE - 1;
    assert_eq!(feed(&chart), said(FeedState::Quiet, ended + LATE));
}

#[test]
fn a_failure_says_what_it_is_and_never_ibkrs_words() {
    for (kind, state, code, retries) in [
        (
            ErrorKind::UnknownSymbol,
            FeedState::Error,
            Some(Code::UnknownSymbol),
            false,
        ),
        (
            ErrorKind::NotInPlan,
            FeedState::Error,
            Some(Code::NotSubscribed),
            false,
        ),
        (
            ErrorKind::RateLimited,
            FeedState::Error,
            Some(Code::RateLimited),
            true,
        ),
        (
            ErrorKind::OvernightUnavailable,
            FeedState::Error,
            Some(Code::OvernightUnavailable),
            false,
        ),
        (
            ErrorKind::Refused(Some("account DU123 at 10.0.0.9".into())),
            FeedState::Error,
            Some(Code::Failed),
            true,
        ),
        (
            ErrorKind::Refused(Some(
                "Trading TWS session is connected from a different IP address".into(),
            )),
            FeedState::Taken,
            None,
            false,
        ),
    ] {
        let market = FakeMarket::new(minutes(10));
        market.set(|market| market.fails = Some(kind.clone()));
        let mut steps = Steps::new(market.clone());
        let chart = steps.open(COIN);
        steps.step(SOON);
        let said = feed(&chart);
        assert_eq!((said.state, said.code), (state, code), "{kind:?}");
        assert_eq!(said.retry_ms.is_some(), retries, "{kind:?}");
        let text = said.message(1).to_text();
        assert!(
            !text.contains("DU123") && !text.contains("10.0.0.9"),
            "{text}"
        );
        // Tried again by itself only when it says so.
        market.set(|market| market.fails = None);
        let asked = market.reads.load(Ordering::SeqCst);
        steps.step(Duration::from_secs(61));
        let again = market.reads.load(Ordering::SeqCst) > asked;
        assert_eq!(again, retries || state == FeedState::Taken, "{kind:?}");
    }
}

/// Asking again is asking the program again, however soon: not even the desk has to have seen that nobody
/// showed the chart, and another phone may still have it open.
#[test]
fn what_failed_for_good_is_asked_about_again_by_whoever_asks_again() {
    for other_phone in [false, true] {
        let market = FakeMarket::new(minutes(10));
        market.set(|market| market.fails = Some(ErrorKind::NotInPlan));
        let mut steps = Steps::new(market.clone());
        let first = steps.open(COIN);
        let other = other_phone.then(|| steps.open(COIN));
        steps.step(SOON);
        assert_eq!(feed(&first).code, Some(Code::NotSubscribed));

        market.set(|market| market.fails = None);
        drop(first);
        let again = steps.open(COIN);
        assert_eq!(feed(&again).state, FeedState::Loading, "not the old answer");
        // The desk says how things stood when it has not seen the new one yet.
        let old = Feed {
            state: FeedState::Error,
            code: Some(Code::NotSubscribed),
            ..Feed::default()
        };
        assert!(!lock(&again.series).set_feed(old));
        steps.step(SOON);
        assert_eq!(feed(&again).code, None);
        assert_eq!(last_close(&again), 109.0);

        // It fails for good later on. The candles from before are not live for whoever asks again.
        market.price(110.0);
        steps.step(SOON);
        assert_eq!(feed(&again).state, FeedState::Live);
        market.set(|market| market.fails = Some(ErrorKind::NotInPlan));
        steps.step(REFRESH);
        assert_eq!(feed(&again).code, Some(Code::NotSubscribed));
        market.set(|market| market.fails = None);
        let held = market.gate.write().unwrap();
        let third = steps.open(COIN);
        steps.step(SOON);
        assert_eq!(feed(&third).state, FeedState::Quiet);
        drop(held);
        steps.step(SOON);
        assert_eq!(feed(&third).state, FeedState::Live);
        drop(other);
    }
}

#[test]
fn a_snapshot_says_what_the_market_is() {
    let told = |interest: &Interest| match sent(interest, None).0 {
        ToPhone::Snapshot { about, candles, .. } => (about, candles.len()),
        other => panic!("{other:?}"),
    };
    let market = FakeMarket::new(minutes(500));
    let mut steps = Steps::new(market.clone());
    let share = steps.open("AAPL");
    steps.step(SOON);
    let (about, count) = told(&share);
    let known = About {
        ticker: Some("AAPL".to_owned()),
        currency: Some("USD".to_owned()),
        decimals: Some(2),
        ..About::default()
    };
    assert_eq!((about, count), (known.clone(), 500));

    // The program answers when it likes. The phones that show it are told, and keep their candles.
    let have = sent(&share, None).1;
    market.set(|market| {
        market.listed = Some(Listed {
            name: Some("APPLE INC COMMON STOCK".to_owned()),
            exchange: Some("NASDAQ".to_owned()),
            tick: Some(0.01),
        });
    });
    drop(share);
    steps.step(SOON);
    let share = steps.open("AAPL");
    until_told(&mut steps, &share);
    match sent(&share, Some(&have)).0 {
        ToPhone::Snapshot { about, reset, .. } => assert_eq!(
            (about, reset),
            (
                About {
                    name: Some("APPLE INC".to_owned()),
                    exchange: Some("NASDAQ".to_owned()),
                    ..known
                },
                false
            )
        ),
        other => panic!("{other:?}"),
    }
    let (_, have) = sent(&share, None);
    steps.step(REFRESH);
    assert!(
        matches!(sent(&share, Some(&have)).0, ToPhone::Update { .. }),
        "said once"
    );
}

fn until_told(steps: &mut Steps, interest: &Interest) {
    let begun = Instant::now();
    while lock(&interest.series).about().name.is_none() {
        assert!(begun.elapsed() < Duration::from_secs(10), "it has no name");
        std::thread::sleep(Duration::from_millis(1));
        steps.step(Duration::from_millis(1));
    }
}

#[test]
fn a_market_is_described_by_its_symbol_then_by_the_program() {
    let listed = Listed {
        name: Some("Bitcoin cryptocurrency".to_owned()),
        exchange: Some("ELSEWHERE".to_owned()),
        tick: Some(0.25),
    };
    let of = |symbol: &str, known: Option<&str>, price: f64, said: &About| {
        let market = VenueSymbol::new(DataSource::Ibkr, symbol);
        let about = about(
            &market,
            known.map(str::to_owned),
            Some(&listed),
            Some(price),
            said,
        );
        let text = |text: Option<String>| text.unwrap_or_default();
        (
            text(about.ticker),
            text(about.name),
            text(about.exchange),
            text(about.currency),
            about.decimals,
        )
    };
    let row = |ticker: &str, name: &str, exchange: &str, currency: &str, decimals| {
        (
            ticker.to_owned(),
            name.to_owned(),
            exchange.to_owned(),
            currency.to_owned(),
            Some(decimals),
        )
    };
    let new = About::default();
    assert_eq!(
        of(COIN, None, 100_000.0, &new),
        row("BTC", "Bitcoin cryptocurrency", "PAXOS", "USD", 2)
    );
    assert_eq!(
        of("EUR.USD@IDEALPRO.USD.CASH.1", Some("Euro"), 1.17, &new),
        row("EUR.USD", "Euro", "IDEALPRO", "USD", 5)
    );
    assert_eq!(
        of("SAP@IBIS.EUR.1", Some("SAP SE"), 200.0, &new),
        row("SAP", "SAP SE", "IBIS", "EUR", 2)
    );
    let (_, name, ..) = of("AAPL261218C00200000", Some("no"), 5.0, &new);
    assert!(name.starts_with("AAPL ") && name.contains("200"), "{name}");
    // A share that falls below 1 is written as it was when it opened.
    assert_eq!(of("PENNY", None, 0.9, &new).4, Some(4));
    let said = About {
        decimals: Some(2),
        ..About::default()
    };
    assert_eq!(of("PENNY", None, 0.9, &said).4, Some(2));
    let steps = [(1.0, 0), (0.25, 2), (0.00005, 5), (0.015_625, 6)];
    for (tick, wanted) in steps {
        assert_eq!(places(tick), Some(wanted), "{tick}");
    }
    assert_eq!((places(f64::NAN), places(0.0)), (None, None));
}

/// The night the exchanges themselves trade is another chart than the one with every venue's, and has
/// no second stream.
#[test]
fn the_exchanges_own_night_is_a_session_of_its_own() {
    let wanted = |session| Key::wanted("AAPL", Timeframe::MINUTE_5, session).unwrap();
    let (night, all) = (wanted(SessionMode::Hours23), wanted(SessionMode::Hours24));
    assert_ne!(night, all);
    assert_eq!(night.market.session(), SessionMode::Hours23);
    assert_eq!(all.market.session(), SessionMode::Hours24);
    // A market with one session only shows that, whatever is asked.
    let coin = Key::wanted(COIN, Timeframe::MINUTE_5, SessionMode::Hours23).unwrap();
    assert_eq!(coin.market.session(), SessionMode::Regular);
}

#[test]
fn a_restored_connection_reads_again_and_a_gap_starts_another_epoch() {
    let market = FakeMarket::new(minutes(700));
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(COIN);
    steps.step(SOON);
    let (_, have) = sent(&chart, None);
    steps.step(SOON);
    assert_eq!(market.reads.load(Ordering::SeqCst), 1);

    let mut later = minutes(700);
    for candle in &mut later {
        candle.open_time += 600 * MINUTE;
    }
    market.set(|market| {
        market.candles = later;
        market.restored = Some(Instant::now() + Duration::from_secs(1));
    });
    steps.step(Duration::from_secs(1));
    assert_eq!(market.reads.load(Ordering::SeqCst), 2);
    match sent(&chart, Some(&have)).0 {
        // Nothing earlier was rewritten: what lies between is only unknown.
        ToPhone::Snapshot { reset, epoch, .. } => assert!(!reset && epoch != have.epoch),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_nights_replace_the_day_session_that_was_shown_first() {
    let whole = minutes(300);
    let day: Vec<Kline> = whole.iter().step_by(2).cloned().collect();
    let market = FakeMarket::new(whole.clone());
    market.set(|market| market.first = Some(day));
    let mut steps = Steps::new(market.clone());
    let held = market.gate.write().unwrap();
    let chart = steps.open(COIN);
    let begun = Instant::now();
    while lock(&chart.series).is_empty() {
        assert!(
            begun.elapsed() < Duration::from_secs(10),
            "the day is shown"
        );
        steps.step(SOON);
    }
    let (first, have) = sent(&chart, None);
    assert!(matches!(first, ToPhone::Snapshot { candles, .. } if candles.len() == 150));
    drop(held);
    steps.step(SOON);
    match sent(&chart, Some(&have)).0 {
        ToPhone::Snapshot { reset, candles, .. } => assert!(reset && candles.len() == 300),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_chart_is_read_once_for_every_phone_and_not_at_all_when_none_shows_it() {
    let market = FakeMarket::new(minutes(500));
    let mut steps = Steps::new(market.clone());
    let (one, two) = (steps.open(COIN), steps.open(COIN));
    steps.step(SOON);
    assert!(Arc::ptr_eq(&one.series, &two.series));
    assert_eq!(market.reads.load(Ordering::SeqCst), 1);
    market.price(700.0);
    steps.step(REFRESH);
    assert_eq!(market.reads.load(Ordering::SeqCst), 2);
    let (_, have) = sent(&one, None);

    drop(one);
    steps.step(REFRESH);
    assert_eq!(market.reads.load(Ordering::SeqCst), 3);
    let series = Arc::clone(&two.series);
    drop(two);
    steps.step(SOON);
    let hears = market.hears.load(Ordering::SeqCst);
    steps.step(REFRESH * 4);
    assert_eq!(market.reads.load(Ordering::SeqCst), 3);
    assert_eq!(market.hears.load(Ordering::SeqCst), hears);
    assert_ne!(lock(&series).feed().state, FeedState::Live);

    // Back within ten minutes, it has not lost its place.
    let back = steps.open(COIN);
    steps.step(SOON);
    assert!(matches!(sent(&back, Some(&have)).0, ToPhone::Update { .. }));
    drop(back);
    steps.step(SOON);
    steps.step(REMEMBERED);
    assert!(steps.bench.followed.is_empty());
    assert!(lock(&steps.desk.shared.asked).series.is_empty());
}

/// Nothing moved the candles of a chart that was given up for the desktop. Let in again it is a new request
/// like any other, and no price makes it live before it has been read.
#[test]
fn a_chart_that_was_given_up_is_not_live_until_it_is_read_again() {
    let market = FakeMarket::new(minutes(500));
    let mut steps = Steps::new(market.clone());
    let chart = steps.open(COIN);
    steps.step(SOON);
    market.price(900.0);
    steps.step(SOON);
    assert_eq!(feed(&chart).state, FeedState::Live);
    market.set(|market| market.room = 0);
    steps.step(SOON);
    steps.step(SOON);
    assert_eq!(feed(&chart).code, Some(Code::Busy));

    market.set(|market| {
        market.room = 40;
        market.history = SPARE_HISTORY;
    });
    let reads = market.reads.load(Ordering::SeqCst);
    steps.step(LONGEST_RETRY);
    market.price(901.0);
    steps.step(SOON);
    let said = feed(&chart);
    assert_eq!((said.state, said.code), (FeedState::Quiet, None));
    let asked = market.reads.load(Ordering::SeqCst);
    assert_eq!(asked, reads, "the desktop keeps the last requests");
    market.set(|market| market.history = SPARE_HISTORY + 1);
    steps.step(SOON);
    steps.step(SOON);
    assert_eq!(market.reads.load(Ordering::SeqCst), reads + 1);
    assert_eq!(feed(&chart).state, FeedState::Live);
}

#[test]
fn the_desktops_charts_come_first() {
    let market = FakeMarket::new(minutes(50));
    let mut steps = Steps::new(market.clone());
    let mut charts: Vec<_> = (0..MAX_FOLLOWED + 1)
        .map(|number| steps.open(&coin(number)))
        .collect();
    for _ in 0..12 {
        steps.step(SOON);
    }
    let busy = |chart: &Interest| feed(chart).code == Some(Code::Busy);
    assert!(charts[..MAX_FOLLOWED].iter().all(|chart| !busy(chart)));
    assert!(busy(&charts[MAX_FOLLOWED]));

    // The desktop takes all the room: the newest goes, and no other until its request is let go.
    market.set(|market| market.room = 0);
    steps.step(SOON);
    steps.step(SOON);
    let given_up = charts.iter().filter(|chart| busy(chart)).count();
    assert_eq!(given_up, 2);
    assert!(busy(&charts[MAX_FOLLOWED - 1]));
    steps.step(LETTING_GO);
    assert_eq!(charts.iter().filter(|chart| busy(chart)).count(), 3);
    // Its candles stay, and with room again it goes on.
    assert!(!lock(&charts[MAX_FOLLOWED - 1].series).is_empty());
    market.set(|market| market.room = SPARE_ROOM);
    drop(charts.remove(0));
    for _ in 0..4 {
        steps.step(LONGEST_RETRY);
    }
    assert!(!charts.iter().any(|chart| busy(chart)));
}

#[test]
fn a_newer_search_replaces_one_that_waits_and_a_late_answer_is_given_up() {
    let market = FakeMarket::new(minutes(5));
    let mut steps = Steps::new(market.clone());
    let (to, mut answers) = tokio::sync::mpsc::unbounded_channel();
    let held = market.gate.write().unwrap();
    for id in 1..=3 {
        steps.desk.ask_search(7, id, format!("{id}"), to.clone());
        if id == 1 {
            steps.bench.look(steps.now);
        }
    }
    // The connection says that the second was replaced.
    assert!(answers.try_recv().is_err());
    steps.bench.look(steps.now + ANSWER_WITHIN * 2);
    let mut late = [answers.try_recv().unwrap(), answers.try_recv().unwrap()];
    late.sort_by_key(|answer| answer.id);
    assert_eq!(late.each_ref().map(|answer| answer.id), [1, 3]);
    for answer in late {
        assert_eq!(
            answer.message,
            ToPhone::error(answer.id, Code::Timeout, None)
        );
    }
    drop(held);
}

#[test]
fn a_hit_names_what_it_is_and_what_to_subscribe_to() {
    let hit = |symbol: &str, full: &str| SearchResult {
        symbol: symbol.to_owned(),
        full_symbol: full.to_owned(),
        source: DataSource::Ibkr,
        price: None,
        event: None,
        base: None,
        quote: None,
        names: Box::default(),
        etf: false,
        future: None,
    };
    let share = item(&hit("AAPL — Apple Inc.", "AAPL")).unwrap();
    assert_eq!(
        (
            share.symbol.as_str(),
            share.ticker.as_str(),
            share.name.as_str(),
            share.kind.as_str()
        ),
        ("AAPL", "AAPL", "Apple Inc.", "stock")
    );
    let coin = item(&hit("BTC — Bitcoin", COIN)).unwrap();
    assert_eq!(
        (coin.ticker.as_str(), coin.kind.as_str()),
        ("BTC", "crypto")
    );
    assert_eq!(coin.exchange.as_deref(), Some("PAXOS"));
    let contract = item(&hit("AAPL Dec 18 2026 200 Call", "AAPL261218C00200000")).unwrap();
    assert_eq!(contract.kind, "option");
    assert_eq!(contract.expiry.as_deref(), Some("2026-12-18"));
    let fund = item(&SearchResult {
        etf: true,
        ..hit("SPY — SPDR", "SPY")
    });
    assert_eq!(fund.unwrap().kind, "fund");
    assert!(item(&hit("x", &"x".repeat(200))).is_none());
    // Where it trades is said once, in fields of its own.
    for (label, full, name) in [
        (
            "AAPL — APPLE INC · MEXI · MXN",
            "AAPL@MEXI.MXN.1",
            "APPLE INC",
        ),
        ("BTC — Bitcoin · CRYPTO · PAXOS · USD", COIN, "Bitcoin"),
        (
            "SPX — S&P 500 · IND · CBOE · USD",
            "SPX@CBOE.USD.IND.1",
            "S&P 500",
        ),
        (
            "MESH7 — Micro E-mini S&P 500",
            "MESH7@CME.USD.FUT.1",
            "Micro E-mini S&P 500",
        ),
    ] {
        assert_eq!(item(&hit(label, full)).unwrap().name, name);
    }
}
