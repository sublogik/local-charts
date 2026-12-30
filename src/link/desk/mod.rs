//! The market data of the link: one thread that asks the desktop's own functions for what the phones
//! show, and keeps each series once however many phones read it.
//!
//! The connections never ask for data themselves. They leave what they want here ([`Desk::subscribe`],
//! [`Desk::ask_older`], [`Desk::ask_search`]) and read the shared [`Series`] when they are woken. What
//! nobody wants any more is seen by its [`Interest`] being gone: nothing is polled from then on.

pub(super) mod series;
pub(crate) mod source;

use super::wire::pc::{About, Candle, Code, FeedState, Item, ToPhone};
use super::wire::{MAX_RESULTS, PAGE};
use crate::model::link::GatewayStatus;
use crate::service::discovery::names::listed_company;
use crate::service::ibkr::Listed;
use crate::service::ibkr::forming::Forming;
use crate::service::ibkr::names_another_session;
use crate::service::notify::Notify;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::search::SearchResult;
use local_charts_market_core::calendar::civil_from_days;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::asset_name::company_name;
use local_charts_market_core::market::history;
use local_charts_market_core::market::ibkr_listing::{self, Kind};
use local_charts_market_core::market::option;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Kline, VenueSymbol};
use series::{Feed, KEPT, Key, Series};
use source::{Heard, Lane, Reading, Source};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// How often a series is read again, as a chart of the desktop's is.
const REFRESH: Duration = Duration::from_secs(5);
/// How long nothing may arrive before a series is no longer live.
const LIVE_FOR_MS: i64 = 60_000;
/// The same for a market the account gets late. The program sends the first bars of one and then nothing, so
/// they are asked for again each minute, and that waits for its turn.
const LATE_FOR_MS: i64 = 180_000;
/// How often the desk looks at everything when nothing wakes it.
const TICK: Duration = Duration::from_secs(1);
/// The least time between two looks: prices can arrive many times a second.
const PACE: Duration = Duration::from_millis(50);
/// Series followed at once, for all phones.
const MAX_FOLLOWED: usize = 16;
/// Series remembered, for a phone that comes back.
const MAX_HELD: usize = 32;
/// How long one that nobody shows is remembered.
const REMEMBERED: Duration = Duration::from_secs(10 * 60);
/// Room the desktop keeps when a phone opens a chart.
const SPARE_ROOM: usize = 4;
/// Requests for candles the desktop can still send at once when a phone's is sent.
const SPARE_HISTORY: usize = 4;
/// After a series is given up, how long the Gateway takes to let its request go.
const LETTING_GO: Duration = Duration::from_secs(60);
/// Reads of candles under way at once, and of nights.
const MAX_READS: usize = 2;
/// How long a phone waits for a page or a search.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);
/// The longest a series that failed waits to be tried again.
const LONGEST_RETRY: Duration = Duration::from_secs(60);

/// Wakes the desk's thread. Any number of calls before it looks are one.
#[derive(Clone)]
struct Wake(mpsc::SyncSender<()>);

impl Wake {
    fn wake(&self) {
        let _ = self.0.try_send(());
    }
}

/// How Gateway stands, and since when.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Status {
    pub gateway: GatewayStatus,
    pub since: Option<i64>,
}

/// One chart of one phone. While it lives the series is kept current.
pub(super) struct Interest {
    pub series: Arc<Mutex<Series>>,
    reader: Arc<tokio::sync::Notify>,
    wake: Wake,
}

impl Drop for Interest {
    fn drop(&mut self) {
        self.wake.wake();
    }
}

/// Where an answer to one request goes.
pub(super) type Answers = tokio::sync::mpsc::UnboundedSender<Answer>;

/// An answer to a request that took a while. The connection checks that it still waits for it.
#[derive(Debug)]
pub(super) struct Answer {
    pub id: u32,
    pub message: ToPhone,
}

struct OlderAsk {
    key: Key,
    id: u32,
    sub: u32,
    before: i64,
    until: Option<Instant>,
    to: Answers,
}

struct SearchAsk {
    phone: u64,
    id: u32,
    query: String,
    until: Option<Instant>,
    to: Answers,
}

#[derive(Default)]
struct Asked {
    series: HashMap<Key, Arc<Mutex<Series>>>,
    interests: Vec<(Key, Weak<Interest>)>,
    older: Vec<OlderAsk>,
    searches: Vec<SearchAsk>,
}

struct Shared {
    asked: Mutex<Asked>,
    status: watch::Sender<Status>,
    stopped: AtomicBool,
    /// The connection may have been away without the desk seeing it (the computer slept).
    read_again: AtomicBool,
}

/// The connections' side of the desk.
#[derive(Clone)]
pub(super) struct Desk {
    shared: Arc<Shared>,
    source: Arc<dyn Source>,
    wake: Wake,
}

impl Desk {
    /// Starts the desk's thread. It ends by itself after [`Self::stop`], and is not waited for: a
    /// request to the program can take a minute.
    pub(super) fn start(source: Arc<dyn Source>) -> std::io::Result<Self> {
        let (wake, woken) = mpsc::sync_channel(1);
        let desk = Self {
            shared: Arc::new(Shared {
                asked: Mutex::default(),
                status: watch::Sender::new(Status::default()),
                stopped: AtomicBool::new(false),
                read_again: AtomicBool::new(false),
            }),
            source: Arc::clone(&source),
            wake: Wake(wake),
        };
        let mut bench = Bench::new(source, Arc::clone(&desk.shared), desk.wake.clone());
        std::thread::Builder::new()
            .name("phone-link-desk".to_owned())
            .spawn(move || bench.run(&woken))?;
        Ok(desk)
    }

    pub(super) fn stop(&self) {
        self.shared.stopped.store(true, Ordering::Release);
        self.wake.wake();
    }

    pub(super) fn status(&self) -> watch::Receiver<Status> {
        self.shared.status.subscribe()
    }

    pub(super) fn gateway(&self) -> GatewayStatus {
        self.shared.status.borrow().gateway
    }

    pub(super) fn now_ms(&self) -> i64 {
        self.source.now_ms()
    }

    pub(super) fn read_again(&self) {
        self.shared.read_again.store(true, Ordering::Release);
        self.wake.wake();
    }

    /// Follows `key` for a phone, which `reader` tells of every change.
    pub(super) fn subscribe(&self, key: Key, reader: Arc<tokio::sync::Notify>) -> Arc<Interest> {
        let mut asked = lock(&self.shared.asked);
        let series = Arc::clone(asked.series.entry(key.clone()).or_insert_with(|| {
            let older = self.source.pages_back(key.timeframe);
            Arc::new(Mutex::new(Series::new(key.clone(), older)))
        }));
        // Under the lock the desk takes them with, so it cannot heed this before it has the interest.
        lock(&series).ask();
        let interest = Arc::new(Interest {
            series,
            reader,
            wake: self.wake.clone(),
        });
        asked.interests.push((key, Arc::downgrade(&interest)));
        drop(asked);
        self.wake.wake();
        interest
    }

    /// Whether showing `key` asks the program for nothing new.
    pub(super) fn is_warm(&self, key: &Key) -> bool {
        let asked = lock(&self.shared.asked);
        let series = asked.series.get(key);
        series.is_some_and(|series| lock(series).is_warm(Instant::now()))
    }

    /// Asks for the candles before `before`, a time as the phone has it.
    pub(super) fn ask_older(&self, key: Key, id: u32, sub: u32, before: i64, to: Answers) {
        lock(&self.shared.asked).older.push(OlderAsk {
            key,
            id,
            sub,
            before,
            until: Some(Instant::now() + ANSWER_WITHIN),
            to,
        });
        self.wake.wake();
    }

    /// Asks for a search. One of the same `phone` that still waits is dropped: the connection has said so.
    pub(super) fn ask_search(&self, phone: u64, id: u32, query: String, to: Answers) {
        let mut asked = lock(&self.shared.asked);
        asked.searches.retain(|ask| ask.phone != phone);
        asked.searches.push(SearchAsk {
            phone,
            id,
            query,
            until: Some(Instant::now() + ANSWER_WITHIN),
            to,
        });
        drop(asked);
        self.wake.wake();
    }
}

type Failure = (Code, Option<u64>);

fn answer(to: &Answers, id: u32, message: Result<ToPhone, Failure>) {
    let message = message.unwrap_or_else(|(code, retry_ms)| ToPhone::error(id, code, retry_ms));
    let _ = to.send(Answer { id, message });
}

/// What a failure is to a phone, and when a subscription tries again by itself. `None`: it does not,
/// because the answer would be the same.
fn failure(error: &ProviderError) -> (Code, Option<Duration>) {
    if names_another_session(error) {
        return (Code::DataTaken, Some(REFRESH * 2));
    }
    match &error.kind {
        ErrorKind::UnknownSymbol => (Code::UnknownSymbol, None),
        ErrorKind::Unsupported { .. } | ErrorKind::NoTimeRange => (Code::UnsupportedInterval, None),
        ErrorKind::NotInPlan => (Code::NotSubscribed, None),
        ErrorKind::OvernightUnavailable => (Code::OvernightUnavailable, None),
        ErrorKind::NoData | ErrorKind::NoOlderData => (Code::NoData, Some(LONGEST_RETRY)),
        ErrorKind::NotListening => (Code::GatewayClosed, Some(REFRESH)),
        ErrorKind::SignedOut => (Code::GatewaySignedOut, Some(REFRESH)),
        ErrorKind::RateLimited => (Code::RateLimited, Some(LONGEST_RETRY)),
        ErrorKind::Interrupted => (Code::Timeout, Some(REFRESH)),
        _ => (Code::Failed, Some(REFRESH * 2)),
    }
}

/// What a job found.
enum Found {
    Candles {
        serial: u64,
        /// The part that is shown while the rest is read.
        partly: bool,
        lane: Lane,
        answer: Result<Reading, ProviderError>,
    },
    /// Whoever asked for the candles was gone when a worker came to it.
    NotNeeded {
        serial: u64,
    },
    Listed {
        serial: u64,
        answer: Option<Listed>,
    },
    Older(Result<Vec<Kline>, ProviderError>),
    Search(Result<Vec<SearchResult>, ProviderError>),
}

/// Sends what a job found, or that it ended without an answer: a job that panics gives its place back.
struct Finder {
    found: mpsc::Sender<Found>,
    wake: Wake,
    lost: Option<Found>,
}

impl Finder {
    fn send(mut self, found: Found) {
        self.lost = Some(found);
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        if let Some(found) = self.lost.take() {
            let _ = self.found.send(found);
            self.wake.wake();
        }
    }
}

/// One series that is followed, or was a while ago.
struct Followed {
    serial: u64,
    key: Key,
    series: Arc<Mutex<Series>>,
    interests: Vec<Weak<Interest>>,
    /// Since when nobody has shown it.
    idle: Option<Instant>,
    held: Vec<Kline>,
    forming: Forming,
    /// It holds only the part that is shown while the rest is read.
    partly: bool,
    reading: bool,
    next_read: Option<Instant>,
    /// When the last read that was answered, or is under way, was asked for.
    read_at: Option<Instant>,
    /// The connection came back then, and it has not been read since.
    restored: Option<Instant>,
    /// It was read since it was followed, and since the connection came back.
    current: bool,
    /// When something last came that its candles hold.
    last_ms: Option<i64>,
    /// When a read last brought another newest candle than was held.
    read_ms: Option<i64>,
    /// How late the prices were that came at `last_ms`, where the account does not get them live.
    late_s: Option<u64>,
    failures: u32,
    failed: Option<(Code, Option<Instant>)>,
    /// The program let it have a place. One without is `busy`.
    admitted: bool,
    /// What the program says it is, once that was asked and answered.
    listed: Asking,
}

/// Whether the program was asked what a market is.
#[derive(Debug, Default)]
enum Asking {
    #[default]
    Not,
    Asked,
    Answered(Listed),
}

impl Followed {
    fn hear(&self, source: &dyn Source, reader: u64, wake: &Notify) -> Heard {
        // Until the overnight page is in place, only the day feed can speak
        // for the candles on screen.
        let day;
        let market = if self.partly {
            day = self.key.market.clone().in_session(SessionMode::Extended);
            &day
        } else {
            &self.key.market
        };
        source.hear(market, self.key.timeframe, reader, wake)
    }

    /// The requests the program keeps open for it: the nights of a US share are one of their own.
    fn streams(&self) -> usize {
        let nights = self.key.market.session() == SessionMode::Hours24
            && self.key.timeframe.is_intraday()
            && ibkr_listing::parse(self.key.market.as_str()).is_none();
        1 + usize::from(nights)
    }

    /// How many of those are not open yet, and so not in what [`Source::room`] counts.
    fn coming(&self) -> usize {
        if !self.admitted || (self.failed.is_some() && !self.reading) {
            0
        } else if self.current {
            usize::from(self.partly)
        } else {
            self.streams()
        }
    }

    /// It has no place with the program any more. What it holds has to be read again, whoever comes back to
    /// it: nothing keeps it current now.
    fn let_go(&mut self) {
        self.admitted = false;
        self.current = false;
    }

    /// Notes when what `heard` says and a price that reached the candles at `landed` came. While prices do
    /// not move (`moves`) an update repeats what is there. A time to come is a clock that was set back.
    fn note(&mut self, heard: Heard, landed: Option<i64>, moves: bool, now_ms: i64) {
        let before = self.last_ms;
        let bars = heard.bars_ms.filter(|_| moves);
        // No live price and seldom an update comes of a market the account gets late: what it has is read.
        // A candle that has ended says nothing of the time after it.
        let read = self
            .read_ms
            .filter(|_| moves && heard.feed.delayed)
            .zip(self.held.last())
            .map(|(read, newest)| {
                let delay_ms = self.key.delay_s() as i64 * 1_000;
                read.min(newest.close_time.saturating_add(delay_ms))
            });
        self.last_ms = [before, bars, landed, read]
            .into_iter()
            .flatten()
            .filter(|at| *at <= now_ms)
            .max();
        if heard.feed.delayed {
            self.late_s = Some(self.key.delay_s());
        } else if self.last_ms != before {
            self.late_s = None;
        }
    }

    fn tell(&self) {
        for interest in self.interests.iter().filter_map(Weak::upgrade) {
            interest.reader.notify_one();
        }
    }

    /// Tells the series what its market is called now.
    fn describe(&mut self, source: &dyn Source) {
        let listed = match &self.listed {
            Asking::Answered(listed) => Some(listed),
            _ => None,
        };
        let mut series = lock(&self.series);
        let said = about(
            &self.key.market,
            source.known_name(&self.key.market),
            listed,
            self.held.last().map(|candle| candle.close),
            series.about(),
        );
        let changed = series.set_about(said);
        drop(series);
        if changed {
            self.tell();
        }
    }

    fn publish(&mut self, rewritten: bool) {
        let sent = self.key.sent(&self.held);
        if lock(&self.series).put(sent, rewritten) {
            self.tell();
        }
        let over = self.held.len().saturating_sub(KEPT);
        self.held.drain(..over);
    }
}

/// The desk's thread and what only it knows.
struct Bench {
    source: Arc<dyn Source>,
    shared: Arc<Shared>,
    wake: Wake,
    /// The same as a call a price or a job can make.
    notify: Notify,
    sender: mpsc::Sender<Found>,
    found: mpsc::Receiver<Found>,
    followed: Vec<Followed>,
    serial: u64,
    reader: u64,
    /// The last time the connection said it came back.
    restored: Option<Instant>,
    /// When one was last given up for the desktop.
    gave_up: Option<Instant>,
    older: Option<OlderAsk>,
    search: Option<SearchAsk>,
}

impl Bench {
    fn new(source: Arc<dyn Source>, shared: Arc<Shared>, wake: Wake) -> Self {
        let (sender, found) = mpsc::channel();
        let waker = wake.clone();
        Self {
            source,
            shared,
            wake,
            notify: Notify::new(move || waker.wake()),
            sender,
            found,
            followed: Vec::new(),
            serial: 0,
            reader: source::new_reader(),
            restored: None,
            gave_up: None,
            older: None,
            search: None,
        }
    }

    fn run(&mut self, woken: &mpsc::Receiver<()>) {
        while !self.shared.stopped.load(Ordering::Acquire) {
            let began = Instant::now();
            self.look(began);
            // Looked at with no chart open too: the page and every phone say how Gateway stands.
            if woken.recv_timeout(TICK) == Err(RecvTimeoutError::Disconnected) {
                return;
            }
            std::thread::sleep(PACE.saturating_sub(began.elapsed()));
        }
    }

    fn look(&mut self, now: Instant) {
        self.take_interests(now);
        while let Ok(found) = self.found.try_recv() {
            self.take(found, now);
        }
        self.follow_link(now);
        self.make_room(now);
        let status = self.follow_state();
        for index in 0..self.followed.len() {
            self.follow(index, status, now);
        }
        self.read_due(now);
        self.give_up_waiting(now);
        self.serve_older(now);
        self.serve_searches(now);
    }

    fn take_interests(&mut self, now: Instant) {
        let mut asked = lock(&self.shared.asked);
        for (key, interest) in std::mem::take(&mut asked.interests) {
            let index = match self.followed.iter().position(|held| held.key == key) {
                Some(index) => index,
                None => {
                    let Some(series) = asked.series.get(&key).cloned() else {
                        continue;
                    };
                    self.serial += 1;
                    self.followed.push(Followed {
                        serial: self.serial,
                        key,
                        series,
                        interests: Vec::new(),
                        idle: Some(now),
                        held: Vec::new(),
                        forming: Forming::default(),
                        partly: false,
                        reading: false,
                        next_read: Some(now),
                        read_at: None,
                        restored: None,
                        current: false,
                        last_ms: None,
                        read_ms: None,
                        late_s: None,
                        failures: 0,
                        failed: None,
                        admitted: false,
                        listed: Asking::Not,
                    });
                    self.followed.len() - 1
                }
            };
            let held = &mut self.followed[index];
            held.interests.push(interest);
            lock(&held.series).heed();
            // What failed for good is not tried again by itself, but whoever asks now wants to know
            // how it is now, however soon after the last who did.
            if matches!(held.failed, Some((_, None))) {
                held.failed = None;
                held.current = false;
                held.failures = 0;
                held.next_read = Some(now);
            }
        }
        for held in &mut self.followed {
            held.interests
                .retain(|interest| interest.strong_count() > 0);
            match (held.interests.is_empty(), held.idle) {
                (true, None) => {
                    held.idle = Some(now);
                    held.let_go();
                    held.next_read = None;
                    let mut series = lock(&held.series);
                    let (state, before) = (series.unread(), series.feed());
                    series.set_feed(Feed {
                        state,
                        last: before.last,
                        delay_s: before.delay_s,
                        ..Feed::default()
                    });
                }
                (false, Some(_)) => {
                    held.idle = None;
                    held.next_read = Some(now);
                    held.failed = None;
                    held.failures = 0;
                    // It may not have been there to answer.
                    if matches!(held.listed, Asking::Asked) {
                        held.listed = Asking::Not;
                    }
                }
                _ => {}
            }
            if held.idle.is_none() {
                lock(&held.series).show(now);
            }
        }
        // Forgotten under the lock that a phone subscribes under, so it cannot be handed one that is.
        let mut idle: Vec<(Instant, u64)> = self
            .followed
            .iter()
            .filter_map(|held| Some((held.idle?, held.serial)))
            .collect();
        idle.sort_unstable_by_key(|(since, _)| std::cmp::Reverse(*since));
        let room = MAX_HELD.saturating_sub(self.followed.len() - idle.len());
        let kept: Vec<u64> = idle
            .iter()
            .take(room)
            .filter(|(since, _)| now.duration_since(*since) < REMEMBERED)
            .map(|(_, serial)| *serial)
            .collect();
        self.followed.retain(|held| {
            let keep = held.idle.is_none() || kept.contains(&held.serial);
            if !keep {
                asked.series.remove(&held.key);
            }
            keep
        });
    }

    /// Looks after the connection as a chart does, while a phone shows one.
    fn follow_link(&mut self, now: Instant) {
        if self.followed.iter().all(|held| held.idle.is_some()) {
            return;
        }
        let link = self.source.link(&self.notify);
        let again = self.shared.read_again.swap(false, Ordering::AcqRel);
        let came_back = link.restored.filter(|_| link.restored != self.restored);
        self.restored = link.restored;
        let Some(at) = came_back.max(again.then_some(now)) else {
            return;
        };
        // Each keeps the time until it has been read: only a few are at once.
        for held in &mut self.followed {
            if held.read_at >= Some(at) {
                continue;
            }
            held.current = false;
            // A new series needs no more than its first read.
            held.restored = held.read_at.and(Some(at));
            if held.idle.is_none() {
                held.next_read = Some(now);
                held.failures = 0;
            }
        }
    }

    fn follow_state(&self) -> Status {
        let Some(gateway) = self.source.state() else {
            return *self.shared.status.borrow();
        };
        let now_ms = self.source.now_ms();
        self.shared.status.send_if_modified(|status| {
            let changed = status.gateway != gateway;
            if changed {
                *status = Status {
                    gateway,
                    since: (gateway != GatewayStatus::Unknown).then_some(now_ms),
                };
            }
            changed
        });
        *self.shared.status.borrow()
    }

    /// The desktop's own charts come first: a new one of a phone's needs room to spare, and when there is
    /// none at all the newest is given up.
    fn make_room(&mut self, now: Instant) {
        let mut followed = 0;
        let room = self.source.room();
        let mut coming: usize = self.followed.iter().map(Followed::coming).sum();
        for held in self.followed.iter_mut().filter(|held| held.idle.is_none()) {
            if !held.admitted && held.next_read.is_some_and(|at| now >= at) {
                let needs = SPARE_ROOM + held.streams() - 1;
                let fits = followed < MAX_FOLLOWED && room >= needs;
                held.failed = (!fits).then_some((Code::Busy, Some(now + LONGEST_RETRY)));
                held.admitted = fits && room >= needs + coming;
                held.next_read = Some(match (held.admitted, fits) {
                    (true, _) => now,
                    // Those admitted before it first take the room they need.
                    (false, true) => now + TICK,
                    (false, false) => now + LONGEST_RETRY,
                });
                coming += held.coming();
            }
            followed += usize::from(held.admitted);
        }
        let waiting = self
            .gave_up
            .is_some_and(|at| now.duration_since(at) < LETTING_GO);
        if room == 0
            && !waiting
            && let Some(newest) = self
                .followed
                .iter_mut()
                .filter(|held| held.admitted)
                .max_by_key(|held| held.serial)
        {
            newest.let_go();
            newest.failed = Some((Code::Busy, Some(now + LONGEST_RETRY)));
            newest.next_read = Some(now + LONGEST_RETRY);
            self.gave_up = Some(now);
        }
    }

    /// Moves the forming candle with the live price and says how the series is doing.
    fn follow(&mut self, index: usize, status: Status, now: Instant) {
        let held = &mut self.followed[index];
        if held.idle.is_some() {
            return;
        }
        let now_ms = self.source.now_ms();
        let heard = if held.admitted {
            held.hear(&*self.source, self.reader, &self.notify)
        } else {
            Heard::default()
        };
        let open = self.source.is_trading(&held.key.market, now_ms);
        let mut landed = None;
        if !held.held.is_empty() && held.admitted {
            landed = held.forming.follow(
                &held.key.market,
                held.key.timeframe,
                &mut held.held,
                heard.feed,
                now_ms,
            );
            held.publish(false);
        }
        // The last prices of the day reach an account that gets them late after the exchange has closed.
        let late_ms = now_ms - held.key.delay_s() as i64 * 1_000;
        let moves = open != Some(false)
            || heard.feed.delayed
                && self.source.is_trading(&held.key.market, late_ms) != Some(false);
        held.note(heard, landed, moves, now_ms);
        let held = &self.followed[index];
        let feed = self.feed_of(held, heard, (open, moves), status, now, now_ms);
        let held = &self.followed[index];
        if lock(&held.series).set_feed(feed) {
            held.tell();
        }
    }

    fn feed_of(
        &self,
        held: &Followed,
        heard: Heard,
        (open, moves): (Option<bool>, bool),
        status: Status,
        now: Instant,
        now_ms: i64,
    ) -> Feed {
        let before = lock(&held.series).feed();
        let feed = Feed {
            state: FeedState::Quiet,
            last: held.last_ms,
            open,
            delay_s: held.late_s,
            ..Feed::default()
        };
        let state = |state| Feed { state, ..feed };
        if matches!(
            status.gateway,
            GatewayStatus::Closed | GatewayStatus::SignedOut
        ) {
            return state(FeedState::Gateway);
        }
        match held.failed {
            Some((Code::DataTaken, _)) => return state(FeedState::Taken),
            Some((code, retry)) => {
                return Feed {
                    code: Some(code),
                    retry_ms: retry.map(|at| at.saturating_duration_since(now).as_millis() as u64),
                    // Said once: the time left would be a new message each second.
                    ..state(FeedState::Error)
                }
                .kept_from(before);
            }
            None => {}
        }
        if held.held.is_empty() {
            return state(FeedState::Loading);
        }
        if heard.feed.taken {
            return state(FeedState::Taken);
        }
        let (arriving, within) = if heard.feed.delayed {
            (FeedState::Delayed, LATE_FOR_MS)
        } else {
            (FeedState::Live, LIVE_FOR_MS)
        };
        let arrives = feed
            .last
            .is_some_and(|last| (0..within).contains(&now_ms.saturating_sub(last)));
        // What arrives has to be for the candles that are shown, and those may not have a hole.
        if arrives && held.current && moves && status.gateway == GatewayStatus::Connected {
            return state(arriving);
        }
        feed
    }

    fn read_due(&mut self, now: Instant) {
        for lane in [Lane::Candles, Lane::Nights] {
            let is_lane = |held: &Followed| (lane == Lane::Nights) == held.partly;
            let mut reading = self
                .followed
                .iter()
                .filter(|held| held.reading && is_lane(held))
                .count();
            let mut due: Vec<(Instant, usize)> = self
                .followed
                .iter()
                .enumerate()
                .filter(|(_, held)| held.admitted && !held.reading && is_lane(held))
                .filter_map(|(index, held)| Some((held.next_read.filter(|at| now >= *at)?, index)))
                .collect();
            due.sort_unstable();
            let mut spare = self.source.history_room();
            for (_, index) in due {
                if reading >= MAX_READS {
                    break;
                }
                // One that is kept is only looked at again. Another asks the program, which answers so
                // many in a time: the desktop's next charts must not wait behind it.
                if !self.followed[index].current || lane == Lane::Nights {
                    if spare <= SPARE_HISTORY {
                        continue;
                    }
                    spare -= 1;
                }
                self.read(index, lane, now);
                reading += 1;
            }
        }
    }

    /// Asks the program what the market is, if there is something the phones are not told yet. It is asked
    /// beside the candles and holds nothing up.
    fn ask_listed(&mut self, index: usize) {
        let held = &mut self.followed[index];
        let market = &held.key.market;
        if !matches!(held.listed, Asking::Not)
            || is_known(market, self.source.known_name(market).is_some())
        {
            return;
        }
        held.listed = Asking::Asked;
        let (serial, market) = (held.serial, held.key.market.clone());
        let finder = self.finder(Found::Listed {
            serial,
            answer: None,
        });
        let source = Arc::clone(&self.source);
        self.source.run(
            Lane::Listed,
            "",
            Box::new(move || {
                let answer = source.listed(&market);
                finder.send(Found::Listed { serial, answer });
            }),
        );
    }

    fn read(&mut self, index: usize, lane: Lane, now: Instant) {
        self.ask_listed(index);
        let held = &mut self.followed[index];
        let restored = held.restored;
        held.reading = true;
        held.read_at = Some(now);
        let key = held.key.clone();
        let slow_part = held.held.is_empty() && lane == Lane::Candles;
        let (serial, still) = (held.serial, held.interests.clone());
        let finder = self.finder(Found::Candles {
            serial,
            partly: false,
            lane,
            answer: Err(interrupted()),
        });
        let source = Arc::clone(&self.source);
        let market = key.market.as_str().to_owned();
        self.source.run(
            lane,
            &market,
            Box::new(move || {
                // Whoever shows it now, if anybody does, came later and is asked about again.
                if still.iter().all(|interest| interest.strong_count() == 0) {
                    return finder.send(Found::NotNeeded { serial });
                }
                let first = slow_part
                    .then(|| source.first(&key.market, key.timeframe))
                    .flatten()
                    // A day session that cannot be read says nothing about the nights.
                    .and_then(Result::ok)
                    .filter(|day| !day.is_empty());
                let partly = first.is_some();
                let answer = match first {
                    Some(day) => Ok(day.into()),
                    None => source.latest(&key.market, key.timeframe, restored),
                };
                finder.send(Found::Candles {
                    serial,
                    partly,
                    lane,
                    answer,
                });
            }),
        );
    }

    fn finder(&self, lost: Found) -> Finder {
        Finder {
            found: self.sender.clone(),
            wake: self.wake.clone(),
            lost: Some(lost),
        }
    }

    fn take(&mut self, found: Found, now: Instant) {
        match found {
            Found::Candles {
                serial,
                partly,
                lane,
                answer,
            } => self.take_candles(serial, partly, lane, answer, now),
            Found::NotNeeded { serial } => {
                let held = self.followed.iter_mut().find(|held| held.serial == serial);
                if let Some(held) = held {
                    held.reading = false;
                    held.next_read = held.idle.is_none().then_some(now);
                }
            }
            Found::Listed { serial, answer } => {
                let held = self.followed.iter_mut().find(|held| held.serial == serial);
                if let (Some(held), Some(listed)) = (held, answer) {
                    held.listed = Asking::Answered(listed);
                    held.describe(&*self.source);
                }
            }
            Found::Older(answer_) => {
                if let Some(ask) = self.older.take() {
                    let message = page(&ask, answer_);
                    answer(&ask.to, ask.id, message);
                }
            }
            Found::Search(found) => {
                if let Some(ask) = self.search.take() {
                    let message = found
                        .map(|hits| ToPhone::Results {
                            id: ask.id,
                            done: true,
                            items: hits.iter().take(MAX_RESULTS).filter_map(item).collect(),
                        })
                        .or_else(|error| match error.kind {
                            ErrorKind::NoData | ErrorKind::UnknownSymbol => Ok(ToPhone::Results {
                                id: ask.id,
                                done: true,
                                items: Vec::new(),
                            }),
                            _ => Err(refused(&error)),
                        });
                    answer(&ask.to, ask.id, message);
                }
            }
        }
    }

    fn take_candles(
        &mut self,
        serial: u64,
        partly: bool,
        lane: Lane,
        answer: Result<Reading, ProviderError>,
        now: Instant,
    ) {
        let Some(held) = self.followed.iter_mut().find(|held| held.serial == serial) else {
            return;
        };
        held.reading = false;
        if held.idle.is_some() || !held.admitted {
            return;
        }
        // Asked for again while it was read: the connection came back.
        let again = held.next_read.is_some_and(|at| held.read_at < Some(at));
        let answer = answer.and_then(|read| {
            if read.candles.is_empty() && held.held.is_empty() {
                Err(ProviderError::new(DataSource::Ibkr, ErrorKind::NoData))
            } else {
                Ok(read)
            }
        });
        match answer {
            Ok(read) => {
                let fresh = read.candles;
                let whole = lane == Lane::Nights;
                let rewritten = !whole && are_rewritten(&held.held, &fresh);
                let refreshed = if whole {
                    // The nights fall between the candles that were shown.
                    history::Refreshed {
                        candles: fresh,
                        restarted: true,
                    }
                } else {
                    history::refreshed_of(
                        DataSource::Ibkr,
                        held.key.market.as_str(),
                        &held.held,
                        fresh,
                        rewritten,
                    )
                };
                if refreshed.candles.last() != held.held.last() {
                    let age = i64::try_from(read.age.as_millis()).unwrap_or(i64::MAX);
                    held.read_ms = Some(self.source.now_ms().saturating_sub(age));
                }
                held.held = refreshed.candles;
                held.partly = partly;
                held.failures = 0;
                held.failed = None;
                // A trade can update the newest candle, but cannot fill a gap in history.
                held.current = !again && !read.stale;
                if held.current {
                    held.restored = None;
                }
                // The price is put back over a read that trails it before a phone sees either.
                let heard = held.hear(&*self.source, self.reader, &self.notify);
                held.forming.follow(
                    &held.key.market,
                    held.key.timeframe,
                    &mut held.held,
                    heard.feed,
                    self.source.now_ms(),
                );
                held.describe(&*self.source);
                held.publish(refreshed.restarted || rewritten);
                held.next_read = Some(if partly || again { now } else { now + REFRESH });
            }
            Err(error) => {
                let (code, retry) = failure(&error);
                held.failures = held.failures.saturating_add(1);
                let wait = retry.map(|first| {
                    (first * 2u32.saturating_pow(held.failures.min(5) - 1)).min(LONGEST_RETRY)
                });
                held.next_read = if again {
                    Some(now)
                } else {
                    wait.map(|wait| now + wait)
                };
                let gone = matches!(code, Code::GatewayClosed | Code::GatewaySignedOut);
                // What Gateway's own state says, unless it says otherwise.
                let shut = self.source.state().is_some_and(|state| {
                    matches!(state, GatewayStatus::Closed | GatewayStatus::SignedOut)
                });
                let code = if gone { Code::Failed } else { code };
                held.failed = (!(gone && shut)).then_some((code, held.next_read));
            }
        }
    }

    /// Says so when what is under way takes too long. Its answer, if one comes, is no longer waited for,
    /// and the next waits for it all the same.
    fn give_up_waiting(&mut self, now: Instant) {
        let late = |to: &Answers, id: u32, until: &mut Option<Instant>| {
            if until.is_some_and(|until| now >= until) {
                *until = None;
                answer(to, id, Err((Code::Timeout, None)));
            }
        };
        if let Some(ask) = &mut self.older {
            late(&ask.to, ask.id, &mut ask.until);
        }
        if let Some(ask) = &mut self.search {
            late(&ask.to, ask.id, &mut ask.until);
        }
    }

    fn serve_older(&mut self, now: Instant) {
        let mut asked = lock(&self.shared.asked);
        for late in asked
            .older
            .extract_if(.., |ask| ask.until.is_some_and(|until| now >= until))
        {
            answer(&late.to, late.id, Err((Code::Timeout, None)));
        }
        asked.older.retain(|ask| !ask.to.is_closed());
        if self.older.is_some()
            || asked.older.is_empty()
            || self.source.history_room() <= SPARE_HISTORY
        {
            return;
        }
        let ask = asked.older.remove(0);
        drop(asked);
        let Some(end_ms) = ask.key.open_ms(ask.before) else {
            answer(&ask.to, ask.id, Err((Code::BadRequest, None)));
            return self.wake.wake();
        };
        let finder = self.finder(Found::Older(Err(interrupted())));
        let (source, key) = (Arc::clone(&self.source), ask.key.clone());
        let market = key.market.as_str().to_owned();
        self.older = Some(ask);
        self.source.run(
            Lane::Older,
            &market,
            Box::new(move || {
                finder.send(Found::Older(source.older(
                    &key.market,
                    key.timeframe,
                    end_ms,
                )));
            }),
        );
    }

    fn serve_searches(&mut self, now: Instant) {
        let mut asked = lock(&self.shared.asked);
        for late in asked
            .searches
            .extract_if(.., |ask| ask.until.is_some_and(|until| now >= until))
        {
            answer(&late.to, late.id, Err((Code::Timeout, None)));
        }
        asked.searches.retain(|ask| !ask.to.is_closed());
        if self.search.is_some()
            || asked.searches.is_empty()
            || !self.source.search_delay().is_zero()
        {
            return;
        }
        let ask = asked.searches.remove(0);
        drop(asked);
        let finder = self.finder(Found::Search(Err(interrupted())));
        let (source, query) = (Arc::clone(&self.source), ask.query.clone());
        self.search = Some(ask);
        self.source.run(
            Lane::Search,
            "",
            Box::new(move || finder.send(Found::Search(source.search(&query)))),
        );
    }
}

impl Feed {
    /// The time to the next try as it was first said, while the failure is the same.
    fn kept_from(self, before: Self) -> Self {
        if before.state == self.state
            && before.code == self.code
            && before.retry_ms >= self.retry_ms
        {
            Self {
                retry_ms: before.retry_ms,
                ..self
            }
        } else {
            self
        }
    }
}

/// Whether `fresh` says other prices than `held` for most candles both have, but the newest: what a
/// split does, and no correction of a few.
fn are_rewritten(held: &[Kline], fresh: &[Kline]) -> bool {
    let prices = |candle: &Kline| (candle.open, candle.high, candle.low, candle.close);
    let closed = &held[..held.len().saturating_sub(1)];
    let mut fresh = fresh.iter().peekable();
    let (mut both, mut other) = (0, 0);
    for held in closed {
        while fresh
            .next_if(|candle| candle.open_time < held.open_time)
            .is_some()
        {}
        if let Some(candle) = fresh.next_if(|candle| candle.open_time == held.open_time) {
            both += 1;
            other += usize::from(prices(candle) != prices(held));
        }
    }
    other * 2 > both
}

fn interrupted() -> ProviderError {
    ProviderError::new(DataSource::Ibkr, ErrorKind::Interrupted)
}

/// A failure of a request that is not a subscription.
fn refused(error: &ProviderError) -> Failure {
    let (code, retry) = failure(error);
    let retry = retry.filter(|_| code == Code::RateLimited);
    (code, retry.map(|wait| wait.as_millis() as u64))
}

fn page(ask: &OlderAsk, answer: Result<Vec<Kline>, ProviderError>) -> Result<ToPhone, Failure> {
    let candles = match answer {
        Ok(candles) => candles,
        Err(error)
            if matches!(
                error.kind,
                ErrorKind::NoOlderData | ErrorKind::NoData | ErrorKind::NoTimeRange
            ) =>
        {
            Vec::new()
        }
        Err(error) => return Err(refused(&error)),
    };
    let mut candles: Vec<Candle> = ask.key.sent(&candles);
    candles.retain(|candle| candle.0 < ask.before);
    let end = candles.is_empty();
    candles.drain(..candles.len().saturating_sub(PAGE));
    Ok(ToPhone::Page {
        id: ask.id,
        sub: ask.sub,
        candles,
        end,
    })
}

/// As much of `text` as a phone has room for.
fn short(text: &str) -> String {
    text.chars().take(120).collect()
}

/// The places a price that moves in steps of `tick` is written with.
fn places(tick: f64) -> Option<u8> {
    (0..=8u8).find(|places| {
        let steps = tick * 10f64.powi(i32::from(*places));
        steps >= 0.5 && (steps - steps.round()).abs() < 1e-6
    })
}

/// Whether the program could add nothing to what a phone is told of `market`, whose name is known when
/// `named`: its symbol says the rest, but for where a US share is listed and how a coin is quoted.
fn is_known(market: &VenueSymbol, named: bool) -> bool {
    let symbol = market.as_str();
    option::parse(symbol).is_some()
        || (named
            && ibkr_listing::parse(symbol).is_some()
            && (DataSource::Ibkr.quoted_decimals(symbol).is_some()
                || DataSource::Ibkr.price_step(symbol, 1.0).is_some()))
}

/// What a phone is told of `market`: the name a search gave it on this computer before the program's
/// own, and the places the desktop writes its prices with before those of the program's smallest step.
/// The places stay as they were `said`: a share that crosses 1 is no other market.
fn about(
    market: &VenueSymbol,
    known: Option<String>,
    listed: Option<&Listed>,
    price: Option<f64>,
    said: &About,
) -> About {
    let symbol = market.as_str();
    let listing = ibkr_listing::parse(symbol);
    let contract = option::parse(symbol);
    let name = contract
        .as_ref()
        .map(|contract| contract.name())
        .or(known)
        .or_else(|| Some(company_name(listed?.name.as_deref()?)));
    let step = price
        .and_then(|price| DataSource::Ibkr.price_step(symbol, price))
        .or_else(|| listed?.tick.filter(|_| price.is_some()));
    About {
        ticker: Some(short(listing.map_or(symbol, |listing| listing.ticker))),
        name: name.map(|name| short(&name)),
        exchange: listing
            .map(|listing| listing.exchange.to_owned())
            .or_else(|| listed?.exchange.as_deref().map(short)),
        currency: Some(listing.map_or("USD", |listing| listing.currency).to_owned()),
        decimals: said.decimals.or_else(|| {
            DataSource::Ibkr
                .quoted_decimals(symbol)
                .or_else(|| places(step?))
        }),
    }
}

/// A hit as a phone lists it. `None` for one it could not subscribe to.
fn item(hit: &SearchResult) -> Option<Item> {
    let symbol = hit.full_symbol.clone();
    if symbol.len() > 128 || !symbol.is_ascii() {
        return None;
    }
    // The picker writes where a listing trades behind its name. Here that has fields of its own.
    let name = listed_company(hit).or(hit.company()).unwrap_or_default();
    let listing = ibkr_listing::parse(&symbol);
    let kind = match listing.map(|listing| listing.kind) {
        _ if option::parse(&symbol).is_some() => "option",
        _ if hit.etf => "fund",
        None | Some(Kind::Stock) => "stock",
        Some(Kind::Future) => "future",
        Some(Kind::ContinuousFuture) => "continuous_future",
        Some(Kind::Index) => "index",
        Some(Kind::Forex) => "forex",
        Some(Kind::Commodity) => "commodity",
        Some(Kind::Crypto) => "crypto",
        Some(Kind::Cfd) => "cfd",
        Some(Kind::MutualFund) => "fund",
        Some(Kind::Bond) => "bond",
    };
    let expiry = match option::parse(&symbol) {
        Some(contract) => {
            let (year, month, day) = civil_from_days(contract.expiry_day);
            Some(format!("{year:04}-{month:02}-{day:02}"))
        }
        None => hit
            .future
            .as_ref()
            .and_then(|future| future.expiry)
            .map(|date| {
                let (year, month, day) = (date / 10_000, date / 100 % 100, date % 100);
                format!("{year:04}-{month:02}-{day:02}")
            }),
    };
    Some(Item {
        ticker: short(listing.map_or(hit.ticker(), |listing| listing.ticker)),
        name: short(name),
        kind: kind.to_owned(),
        exchange: listing.map(|listing| listing.exchange.to_owned()),
        currency: listing.map(|listing| listing.currency.to_owned()),
        expiry,
        symbol,
    })
}

impl Key {
    /// The series a phone names, at the closest hours the market has. The error is the subscription's.
    pub(super) fn wanted(
        symbol: &str,
        timeframe: local_charts_market_core::Timeframe,
        session: SessionMode,
    ) -> Result<Self, Code> {
        let market = local_charts_market_core::VenueSymbol::new(DataSource::Ibkr, symbol)
            .in_session(session)
            .for_timeframe(timeframe);
        if market.plan(timeframe).is_none() {
            return Err(Code::UnsupportedInterval);
        }
        Ok(Self { market, timeframe })
    }
}

#[cfg(test)]
pub(super) mod tests;
