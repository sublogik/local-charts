//! Everything the app asks IBKR Desktop goes through here, one request at a time: the program's
//! server has one worker, so a second request would only wait there where it cannot be reordered.
//!
//! One thread owns the connection. It starts with the first request and ends a minute after the
//! last. It keeps IBKR's limits (a request over them is refused, and an address that keeps asking is
//! shut out for good), the brokerage session, and the answers nobody waited long enough for.

use super::config::{Access, Proof};
use super::endpoint::Endpoint;
use crate::service::net::agent;
use crate::service::work_queue::{self, Urgency};
use local_charts_market::ports::gateway::{DesktopFault, Error};
use local_charts_market_core::lock::lock;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The largest answer read: a thousand bars are a tenth of a megabyte.
const LARGEST_ANSWER: u64 = 8 * 1024 * 1024;
/// How IBKR's Web API names its paths. The program adds nothing of its own to a path.
const PREFIX: &str = "/v1/api";

/// Which of IBKR's limits a request counts against.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Lookup,
    Snapshot,
    History,
    Scan,
    Upkeep,
}

/// What this app allows itself, below what IBKR does, as IBKR Desktop itself asks with the same
/// account: 10 requests a second, of which 50 for history in a minute, and one scan a second
/// (<https://www.interactivebrokers.com/docs/web-api/v1/pacing-limitations>).
#[derive(Clone, Debug)]
pub(super) struct Limits {
    /// Between any two requests.
    pub(super) gap: Duration,
    pub(super) window: Duration,
    /// History requests in a window.
    pub(super) history: usize,
    /// How many of those may be for older candles and for what no chart shows.
    pub(super) history_low: usize,
    pub(super) scan_gap: Duration,
    /// Between two reads of the live prices.
    pub(super) live_gap: Duration,
    /// How long nothing is sent after the first refusal for pace, the second in a row, and so on.
    pub(super) pauses: [Duration; 5],
    /// How long a chart waits for one answer, and how long anything else does.
    pub(super) shown_waits: Duration,
    pub(super) others_wait: Duration,
    /// How long a failed connection is believed.
    pub(super) believed: Duration,
    pub(super) tickle: Duration,
    /// How long the session may take to open once asked for, and how long until it is asked for
    /// again, as IBKR ends it every night.
    pub(super) session_opens: Duration,
    pub(super) session_again: Duration,
    /// How long a price line stays open when nobody asks for it.
    pub(super) line_idle: Duration,
    pub(super) worker_idle: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        let seconds = Duration::from_secs;
        Self {
            gap: Duration::from_millis(125),
            window: seconds(60),
            history: 40,
            history_low: 25,
            scan_gap: seconds(1),
            live_gap: seconds(1),
            pauses: [60, 120, 300, 600, 900].map(seconds),
            shown_waits: seconds(15),
            others_wait: seconds(45),
            believed: seconds(4),
            tickle: seconds(60),
            session_opens: seconds(1),
            session_again: seconds(60),
            line_idle: seconds(20),
            worker_idle: seconds(60),
        }
    }
}

/// When the next request may go.
#[derive(Default)]
struct Pace {
    last: Option<Instant>,
    /// The history requests of the last window, and whether each was one of the less urgent.
    history: VecDeque<(Instant, bool)>,
    scan: Option<Instant>,
    live: Option<Instant>,
    paused: Option<Instant>,
    /// Refusals for pace since the last answer.
    strikes: usize,
}

impl Pace {
    /// How long a request has to wait still.
    fn wait(
        &mut self,
        limits: &Limits,
        kind: Kind,
        live: bool,
        low: bool,
        now: Instant,
    ) -> Duration {
        let after = |last: Option<Instant>, gap: Duration| {
            last.map_or(Duration::ZERO, |last| {
                (last + gap).saturating_duration_since(now)
            })
        };
        let mut wait = after(self.last, limits.gap).max(self.pause_left(now));
        match kind {
            Kind::Scan => wait = wait.max(after(self.scan, limits.scan_gap)),
            Kind::Snapshot if live => wait = wait.max(after(self.live, limits.live_gap)),
            Kind::History => {
                self.history
                    .retain(|(at, _)| now.saturating_duration_since(*at) < limits.window);
                let over = |sent: Vec<Instant>, most: usize| {
                    sent.len()
                        .checked_sub(most)
                        .map_or(Duration::ZERO, |first| {
                            after(Some(sent[first]), limits.window)
                        })
                };
                let all = self.history.iter().map(|(at, _)| *at).collect();
                wait = wait.max(over(all, limits.history));
                if low {
                    let low = self.history.iter().filter(|(_, low)| *low);
                    let low = low.map(|(at, _)| *at).collect();
                    wait = wait.max(over(low, limits.history_low));
                }
            }
            _ => {}
        }
        wait
    }

    fn sent(&mut self, kind: Kind, live: bool, low: bool, now: Instant) {
        self.last = Some(now);
        match kind {
            Kind::Scan => self.scan = Some(now),
            Kind::Snapshot if live => self.live = Some(now),
            Kind::History => self.history.push_back((now, low)),
            _ => {}
        }
    }

    fn pause_left(&self, now: Instant) -> Duration {
        self.paused
            .map_or(Duration::ZERO, |until| until.saturating_duration_since(now))
    }

    fn refused(&mut self, limits: &Limits, now: Instant) {
        let pause = limits.pauses[self.strikes.min(limits.pauses.len() - 1)];
        self.strikes += 1;
        self.paused = Some(now + pause);
    }

    fn answered(&mut self) {
        self.strikes = 0;
        self.paused = None;
    }
}

pub(super) type Answer = Result<Arc<Value>, Error>;

/// Where an answer is left for everyone who asked the same.
#[derive(Default)]
struct Slot {
    answer: Mutex<Option<Answer>>,
    came: Condvar,
}

struct Job {
    endpoint: Endpoint,
    urgency: Urgency,
    /// One read of the live prices, which has a place of its own.
    live: bool,
    /// The market it is for, to put the focused chart first.
    ticker: String,
    since: Instant,
    slot: Arc<Slot>,
}

impl Job {
    fn is_low(&self) -> bool {
        matches!(self.urgency, Urgency::Older | Urgency::Background)
    }

    /// Lower goes first. Waiting lifts a request, so that none waits for ever.
    fn rank(&self, focus: &str, now: Instant) -> (bool, u64, bool, Instant) {
        let level = match self.urgency {
            Urgency::Shown => 0,
            Urgency::Study => 1,
            Urgency::Older => 2,
            Urgency::Background => 3,
        };
        let lifted = now.saturating_duration_since(self.since).as_secs() / 5;
        (
            !self.live,
            u64::saturating_sub(level, lifted),
            self.ticker != focus,
            self.since,
        )
    }
}

/// What was asked of the program since launch, for Help.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Counts {
    pub(super) connections: u64,
    pub(super) pages: u64,
    pub(super) quotes: u64,
    pub(super) scans: u64,
    pub(super) searches: u64,
    pub(super) refused: u64,
    pub(super) backed_off: u64,
}

struct State {
    waiting: Vec<Job>,
    /// What is being asked now.
    current: Option<(Endpoint, Arc<Slot>)>,
    pace: Pace,
    focus: String,
    /// Changes with the settings and whenever what was held no longer counts; the worker then
    /// begins with a new connection.
    epoch: u64,
    running: bool,
    /// Why nothing is asked now, and until when that is believed (`None`: until the person has
    /// changed something).
    down: Option<(Error, Option<Instant>)>,
    up: bool,
    /// The person asked for a look: the session may be asked for at once.
    tested: bool,
    /// The price lines the program holds open for this app, and when each was last wanted.
    lines: HashMap<i64, Instant>,
    /// Answers that came after everyone had given up.
    late: Vec<(Endpoint, Instant, Arc<Value>)>,
    counts: Counts,
}

type AccessSource = Box<dyn Fn() -> Access + Send + Sync>;

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    limits: Limits,
    access: AccessSource,
}

pub(super) struct Queue(Arc<Shared>);

fn too_many() -> Error {
    Error::Refused {
        code: 100,
        message: "pacing: too many requests".to_owned(),
    }
}

impl Queue {
    /// `access` is asked on the worker, so it may read the system's password storage.
    pub(super) fn new(limits: Limits, access: impl Fn() -> Access + Send + Sync + 'static) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State {
                waiting: Vec::new(),
                current: None,
                pace: Pace::default(),
                focus: String::new(),
                epoch: 0,
                running: false,
                down: None,
                up: false,
                tested: false,
                lines: HashMap::new(),
                late: Vec::new(),
                counts: Counts::default(),
            }),
            changed: Condvar::new(),
            limits,
            access: Box::new(access),
        }))
    }

    pub(super) fn limits(&self) -> &Limits {
        &self.0.limits
    }

    /// The chart whose requests go before the others'.
    pub(super) fn focus(&self, ticker: &str) {
        let mut state = lock(&self.0.state);
        if state.focus != ticker {
            ticker.clone_into(&mut state.focus);
        }
    }

    #[cfg(test)]
    pub(super) fn lane_d2_online_without_io(&self) {
        lock(&self.0.state).up = true;
    }

    pub(super) fn is_up(&self) -> bool {
        lock(&self.0.state).up
    }

    pub(super) fn epoch(&self) -> u64 {
        lock(&self.0.state).epoch
    }

    pub(super) fn counts(&self) -> Counts {
        lock(&self.0.state).counts
    }

    /// History requests of the last minute, and how long nothing is sent still.
    pub(super) fn budget(&self) -> (usize, Duration) {
        let state = lock(&self.0.state);
        let now = Instant::now();
        let recent = state.pace.history.iter();
        let recent = recent
            .filter(|(at, _)| now.saturating_duration_since(*at) < self.0.limits.window)
            .count();
        (recent, state.pace.pause_left(now))
    }

    /// Forgets the last failure, and that the connection is known to be good.
    pub(super) fn look_again(&self) {
        let mut state = lock(&self.0.state);
        state.down = None;
        state.up = false;
        state.tested = true;
    }

    /// Everything held belongs to a connection that is no longer used. IBKR's limits go on: they
    /// count for the account.
    pub(super) fn forget(&self) {
        let mut state = lock(&self.0.state);
        state.epoch += 1;
        state.down = None;
        state.up = false;
        state.late.clear();
        for job in std::mem::take(&mut state.waiting) {
            give(&job.slot, Err(Error::ConnectionLost));
        }
        // The lines are closed now rather than after a while: TWS counts them for the account too.
        if let Some(idle) = Instant::now().checked_sub(self.0.limits.line_idle) {
            state.lines.values_mut().for_each(|at| *at = idle);
        }
        drop(state);
        self.0.changed.notify_all();
    }

    /// Those of `conids` a price line may be open for, with `most` lines in all, and notes that
    /// they are wanted.
    pub(super) fn admit(&self, conids: &[i64], most: usize) -> Vec<i64> {
        let mut state = lock(&self.0.state);
        let now = Instant::now();
        conids
            .iter()
            .copied()
            .filter(|conid| {
                let room = state.lines.contains_key(conid) || state.lines.len() < most;
                if room {
                    state.lines.insert(*conid, now);
                }
                room
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn open_lines(&self) -> usize {
        lock(&self.0.state).lines.len()
    }

    pub(super) fn ask(&self, endpoint: Endpoint, ticker: &str) -> Answer {
        self.ask_as(endpoint, ticker, work_queue::urgency(), false)
    }

    /// The one read a second of the prices of the charts on screen.
    pub(super) fn ask_live(&self, endpoint: Endpoint) -> Answer {
        self.ask_as(endpoint, "", Urgency::Shown, true)
    }

    pub(super) fn ask_as(
        &self,
        endpoint: Endpoint,
        ticker: &str,
        urgency: Urgency,
        live: bool,
    ) -> Answer {
        let now = Instant::now();
        let slot = {
            let mut state = lock(&self.0.state);
            if let Some((why, until)) = &state.down {
                if until.is_none_or(|until| until > now) {
                    return Err(why.clone());
                }
                state.down = None;
            }
            if !state.pace.pause_left(now).is_zero() {
                state.counts.backed_off += 1;
                return Err(too_many());
            }
            if let Some(at) = state.late.iter().position(|(held, ..)| *held == endpoint) {
                let (_, came, answer) = state.late.swap_remove(at);
                // What ends now is soon out of date.
                let good = match &endpoint {
                    Endpoint::History(ask) if ask.end.is_some() => 60,
                    _ => 10,
                };
                if came.elapsed() < Duration::from_secs(good) {
                    return Ok(answer);
                }
            }
            let slot = if let Some(job) = state
                .waiting
                .iter_mut()
                .find(|job| job.endpoint == endpoint)
            {
                job.live |= live;
                if (urgency as u8) < (job.urgency as u8) {
                    job.urgency = urgency;
                }
                Arc::clone(&job.slot)
            } else if let Some((asked, slot)) = &state.current
                && *asked == endpoint
            {
                Arc::clone(slot)
            } else {
                let slot = Arc::<Slot>::default();
                state.waiting.push(Job {
                    endpoint,
                    urgency,
                    live,
                    ticker: ticker.to_owned(),
                    since: now,
                    slot: Arc::clone(&slot),
                });
                slot
            };
            self.0.run(&mut state);
            slot
        };
        self.0.changed.notify_all();
        let limits = &self.0.limits;
        let patience = match urgency {
            Urgency::Shown | Urgency::Study => limits.shown_waits,
            Urgency::Older | Urgency::Background => limits.others_wait,
        };
        work_queue::while_waiting(|| {
            let mut answer = lock(&slot.answer);
            loop {
                if let Some(answer) = &*answer {
                    return answer.clone();
                }
                let left = (now + patience).saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(Error::TimedOut);
                }
                answer = slot
                    .came
                    .wait_timeout(answer, left)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
            }
        })
    }

    /// Opens the connection and the session, unless they are.
    pub(super) fn check(&self) -> Result<(), Error> {
        if self.is_up() {
            return Ok(());
        }
        self.ask_as(Endpoint::AuthStatus, "", Urgency::Shown, false)
            .map(|_| ())
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.running = false;
        state.epoch += 1;
        state.waiting.clear();
        drop(state);
        self.0.changed.notify_all();
    }
}

fn give(slot: &Slot, answer: Answer) {
    *lock(&slot.answer) = Some(answer);
    slot.came.notify_all();
}

/// What the worker does next.
enum Next {
    Ask(Job),
    /// Close the price line of a contract nobody asks about.
    Close(i64),
    Tickle,
}

impl Shared {
    fn run(self: &Arc<Self>, state: &mut State) {
        if state.running {
            return;
        }
        let shared = Arc::clone(self);
        state.running = std::thread::Builder::new()
            .name("ibkr-desktop".to_owned())
            .spawn(move || shared.work())
            .is_ok();
    }

    fn work(&self) {
        let mut link = Link::default();
        let mut worked = Instant::now();
        let mut state = lock(&self.state);
        while state.running {
            if link.epoch != state.epoch {
                link = Link {
                    epoch: state.epoch,
                    ..Link::default()
                };
            }
            let now = Instant::now();
            let next = match self.next(&mut state, &link, now) {
                Ok(next) => next,
                Err(wait) => {
                    if state.waiting.is_empty()
                        && state.lines.is_empty()
                        && now.saturating_duration_since(worked) >= self.limits.worker_idle
                    {
                        state.running = false;
                        return;
                    }
                    let wait = wait.clamp(Duration::from_millis(1), Duration::from_secs(1));
                    state = self
                        .changed
                        .wait_timeout(state, wait)
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .0;
                    continue;
                }
            };
            match next {
                Next::Ask(job) => {
                    worked = now;
                    state.current = Some((job.endpoint.clone(), Arc::clone(&job.slot)));
                    drop(state);
                    let answer = link.answer(self, &job.endpoint, job.live, job.is_low());
                    state = lock(&self.state);
                    state.current = None;
                    let answer = if state.epoch == link.epoch {
                        self.settle(&mut state, answer)
                    } else {
                        Err(Error::ConnectionLost)
                    };
                    if let Ok(value) = &answer
                        && Arc::strong_count(&job.slot) == 1
                        && job.endpoint.kind() == Kind::History
                    {
                        state.late.truncate(15);
                        state
                            .late
                            .insert(0, (job.endpoint, Instant::now(), Arc::clone(value)));
                    }
                    give(&job.slot, answer);
                }
                Next::Close(conid) => {
                    state.lines.remove(&conid);
                    drop(state);
                    // A line that is not open is refused, which changes nothing.
                    let closed = link.answer(self, &Endpoint::Unsubscribe { conid }, false, true);
                    state = lock(&self.state);
                    if matches!(
                        closed,
                        Err(Error::NotRunning(_) | Error::Disconnected | Error::Desktop(_))
                    ) {
                        state.lines.clear();
                    }
                }
                Next::Tickle => {
                    drop(state);
                    link.tickle(self);
                    state = lock(&self.state);
                }
            }
        }
    }

    /// The most urgent of what may be sent now, or how long until that changes.
    fn next(&self, state: &mut State, link: &Link, now: Instant) -> Result<Next, Duration> {
        // The queue's own hold is the only one left: everyone who asked has gone.
        state.waiting.retain(|job| Arc::strong_count(&job.slot) > 1);
        let mut soonest = Duration::from_secs(1);
        let mut best: Option<usize> = None;
        for (at, job) in state.waiting.iter().enumerate() {
            let kind = job.endpoint.kind();
            let wait = state
                .pace
                .wait(&self.limits, kind, job.live, job.is_low(), now);
            if !wait.is_zero() {
                soonest = soonest.min(wait);
            } else if best.is_none_or(|best| {
                job.rank(&state.focus, now) < state.waiting[best].rank(&state.focus, now)
            }) {
                best = Some(at);
            }
        }
        if let Some(at) = best {
            return Ok(Next::Ask(state.waiting.remove(at)));
        }
        let wait = state
            .pace
            .wait(&self.limits, Kind::Upkeep, false, true, now);
        if !wait.is_zero() {
            return Err(soonest.min(wait));
        }
        if let Some(conid) = state
            .lines
            .iter()
            .find(|(_, at)| now.saturating_duration_since(**at) >= self.limits.line_idle)
            .map(|(conid, _)| *conid)
        {
            return Ok(Next::Close(conid));
        }
        if link.wants_tickle(self.limits.tickle, now) {
            return Ok(Next::Tickle);
        }
        Err(soonest)
    }

    /// What an answer says about the connection as a whole.
    fn settle(&self, state: &mut State, answer: Answer) -> Answer {
        let now = Instant::now();
        let for_all = match &answer {
            Ok(_) => {
                state.up = true;
                return answer;
            }
            // Nothing more is sent with a token the program refused, until it is another.
            Err(why @ Error::Desktop(DesktopFault::Token)) => Some((why.clone(), None)),
            Err(
                why @ (Error::NotRunning(_)
                | Error::Disconnected
                | Error::Desktop(DesktopFault::Certificate | DesktopFault::NoCertificate)),
            ) => Some((why.clone(), Some(now + self.limits.believed))),
            Err(why @ Error::Refused { code: 100, .. }) => {
                let why = why.clone();
                for job in std::mem::take(&mut state.waiting) {
                    give(&job.slot, Err(why.clone()));
                }
                None
            }
            Err(_) => None,
        };
        if let Some(down) = for_all {
            state.up = false;
            for job in std::mem::take(&mut state.waiting) {
                give(&job.slot, Err(down.0.clone()));
            }
            if matches!(down.0, Error::NotRunning(_)) {
                state.lines.clear();
            }
            state.down = Some(down);
        }
        answer
    }
}

/// The connection of one epoch, which the worker alone uses.
#[derive(Default)]
struct Link {
    epoch: u64,
    /// With the port and what the program was told and shown.
    agent: Option<(ureq::Agent, u16, Proof)>,
    /// The paths are asked without [`PREFIX`].
    bare: bool,
    /// The brokerage session is open, as far as is known.
    open: bool,
    /// When the session was last asked for.
    asked_to_open: Option<Instant>,
    /// When the session was last asked after, and whether anything was asked since.
    tended: Option<Instant>,
    used: bool,
}

/// What came back: the status and the words, before they are given a meaning.
struct Reply {
    status: u16,
    body: Vec<u8>,
}

impl Link {
    fn wants_tickle(&self, every: Duration, now: Instant) -> bool {
        self.open
            && self.used
            && self
                .tended
                .is_some_and(|at| now.saturating_duration_since(at) >= every)
    }

    /// Asks `endpoint`, with the session open.
    fn answer(&mut self, shared: &Shared, endpoint: &Endpoint, live: bool, low: bool) -> Answer {
        if *endpoint == Endpoint::AuthStatus {
            self.open = false;
        }
        if !self.open {
            // A line is closed because nobody asks for it, or because Trader Workstation is asked
            // instead: no reason to sign in.
            self.open_session(shared, !matches!(endpoint, Endpoint::Unsubscribe { .. }))?;
        }
        if *endpoint == Endpoint::AuthStatus {
            return Ok(Arc::new(Value::Null));
        }
        self.used = true;
        let answer = self.read(shared, endpoint, live, low);
        if matches!(
            answer,
            Err(Error::Disconnected | Error::ConnectionLost | Error::NotRunning(_))
        ) || matches!(&answer, Err(Error::TimedOut))
        {
            self.open = false;
        }
        answer
    }

    /// Finds the brokerage session open, or asks for it if it `may_open` one.
    fn open_session(&mut self, shared: &Shared, may_open: bool) -> Result<(), Error> {
        let status = match self.read(shared, &Endpoint::AuthStatus, false, false) {
            // Whether the paths begin with the prefix is IBKR's to say.
            Err(Error::Refused { code: 404, .. }) if !self.bare => {
                self.bare = true;
                self.read(shared, &Endpoint::AuthStatus, false, false)
            }
            answer => answer,
        }?;
        let (mut authenticated, competing) = standing(&status)?;
        let may_ask = may_open && {
            let tested = std::mem::take(&mut lock(&shared.state).tested);
            tested
                || self
                    .asked_to_open
                    .is_none_or(|at| at.elapsed() >= shared.limits.session_again)
        };
        if !authenticated && !competing && may_ask {
            self.asked_to_open = Some(Instant::now());
            self.read(shared, &Endpoint::OpenSession, false, false)?;
            std::thread::sleep(shared.limits.session_opens);
            let status = self.read(shared, &Endpoint::AuthStatus, false, false)?;
            authenticated = standing(&status)?.0;
        }
        if !authenticated {
            return Err(Error::Disconnected);
        }
        self.open = true;
        self.tended = Some(Instant::now());
        self.used = false;
        lock(&shared.state).counts.connections += 1;
        Ok(())
    }

    /// Keeps the session from ending. The answer holds a session token, which is not kept.
    fn tickle(&mut self, shared: &Shared) {
        self.tended = Some(Instant::now());
        self.used = false;
        let open = self
            .read(shared, &Endpoint::Tickle, false, true)
            .is_ok_and(|answer| {
                let status = &answer["iserver"]["authStatus"];
                // An answer that says nothing about the session does not end it.
                status.is_null() || standing(status).is_ok_and(|(open, _)| open)
            });
        if !open {
            self.open = false;
        }
    }

    fn read(&mut self, shared: &Shared, endpoint: &Endpoint, live: bool, low: bool) -> Answer {
        let answer = self
            .send(shared, endpoint, live, low)
            .and_then(|reply| meaning(reply.status, &reply.body));
        let mut state = lock(&shared.state);
        match &answer {
            Err(Error::Refused { code: 100, .. }) => {
                state.pace.refused(&shared.limits, Instant::now());
                state.counts.refused += 1;
            }
            Err(Error::Refused { .. }) => {
                state.pace.answered();
                state.counts.refused += 1;
            }
            Ok(_) => state.pace.answered(),
            Err(_) => {}
        }
        drop(state);
        if let Err(Error::Refused { code, .. }) = &answer {
            // The path names no market, and IBKR's words are for the person who asked.
            crate::service::diagnostics::record_provider(
                local_charts_market_core::DataSource::Ibkr,
                "refused",
                &format!("code {code}"),
                "IBKR Desktop",
            );
        }
        answer.map(Arc::new)
    }

    fn send(
        &mut self,
        shared: &Shared,
        endpoint: &Endpoint,
        live: bool,
        low: bool,
    ) -> Result<Reply, Error> {
        let kind = endpoint.kind();
        // Opening the session comes between two requests, so the pace is asked here as well.
        loop {
            let mut state = lock(&shared.state);
            let now = Instant::now();
            let wait = state.pace.wait(&shared.limits, kind, live, low, now);
            if wait.is_zero() {
                state.pace.sent(kind, live, low, now);
                let counts = &mut state.counts;
                match kind {
                    Kind::History => counts.pages += 1,
                    Kind::Snapshot => counts.quotes += 1,
                    Kind::Scan => counts.scans += 1,
                    Kind::Lookup => counts.searches += 1,
                    Kind::Upkeep => {}
                }
                break;
            }
            if !state.pace.pause_left(now).is_zero() {
                return Err(too_many());
            }
            drop(state);
            std::thread::sleep(wait);
        }
        if self.agent.is_none() {
            let Access { port, proof } = (shared.access)();
            let here = || Error::NotRunning(format!("127.0.0.1:{port}"));
            if !agent::listens_locally(port) {
                return Err(here());
            }
            let proof = proof.map_err(Error::Desktop)?;
            let agent = agent::for_pinned_loopback(port, &proof.certificate).ok_or_else(here)?;
            self.agent = Some((agent, port, proof));
        }
        let Some((agent, port, proof)) = &self.agent else {
            return Err(Error::ConnectionLost);
        };
        let prefix = if self.bare { "" } else { PREFIX };
        let port = *port;
        let mut url = format!("https://127.0.0.1:{port}{prefix}{}", endpoint.path());
        let query = endpoint.query();
        if !query.is_empty() {
            url.push('?');
            url.push_str(&query);
        }
        let token = proof.token.header();
        let sent = match endpoint.body() {
            Some(body) => agent
                .post(&url)
                .header("Authorization", &token)
                .header("Content-Type", "application/json")
                .send(body),
            None => agent.get(&url).header("Authorization", &token).call(),
        };
        let reply = sent.and_then(|mut response| {
            Ok(Reply {
                status: response.status().as_u16(),
                body: response
                    .body_mut()
                    .with_config()
                    .limit(LARGEST_ANSWER)
                    .read_to_vec()?,
            })
        });
        reply.map_err(|error| {
            self.agent = None;
            let error = transport(&error, port);
            // A connection that broke is a program that was closed, if nothing listens any more.
            if error == Error::ConnectionLost && !agent::listens_locally(port) {
                return Error::NotRunning(format!("127.0.0.1:{port}"));
            }
            error
        })
    }
}

/// Why no answer came at all.
fn transport(error: &ureq::Error, port: u16) -> Error {
    use tokio_rustls::rustls;
    let not_running = || Error::NotRunning(format!("127.0.0.1:{port}"));
    let certificate = |error: &rustls::Error| matches!(error, rustls::Error::InvalidCertificate(_));
    match error {
        ureq::Error::Rustls(error) if certificate(error) => {
            Error::Desktop(DesktopFault::Certificate)
        }
        ureq::Error::Io(error) => {
            let tls = error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>());
            if tls.is_some_and(certificate) {
                Error::Desktop(DesktopFault::Certificate)
            } else if error.kind() == std::io::ErrorKind::ConnectionRefused {
                not_running()
            } else {
                Error::ConnectionLost
            }
        }
        ureq::Error::ConnectionFailed | ureq::Error::Timeout(ureq::Timeout::Connect) => {
            not_running()
        }
        ureq::Error::Timeout(_) => Error::TimedOut,
        ureq::Error::BodyExceedsLimit(_) => Error::Malformed("the answer is too long".to_owned()),
        _ => Error::ConnectionLost,
    }
}

/// Whether the brokerage session is open, and whether another program holds it.
fn standing(status: &Value) -> Result<(bool, bool), Error> {
    // One example of IBKR's nests it.
    let nested = &status["success"]["value"];
    let status = if nested.is_object() { nested } else { status };
    let authenticated = status["authenticated"]
        .as_bool()
        .ok_or_else(|| Error::Malformed("authenticated".to_owned()))?;
    Ok((
        authenticated,
        status["competing"].as_bool().unwrap_or(false),
    ))
}

/// What the answer `body` with `status` says. IBKR writes a refusal in several forms, and with a
/// status of success too.
fn meaning(status: u16, body: &[u8]) -> Result<Value, Error> {
    let read: Option<Value> = serde_json::from_slice(body).ok();
    let field = |name: &str| {
        read.as_ref()
            .and_then(|value| value.get(name))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let said = field("error")
        .or_else(|| field("detail"))
        .or_else(|| field("reason"))
        .or_else(|| field("title"));
    let by_program = field("source").as_deref() == Some("proxy");
    match status {
        200..=299 => {
            if let Some(said) = field("error") {
                return Err(refusal(status, &said));
            }
            read.or_else(|| body.is_empty().then_some(Value::Null))
                .ok_or_else(|| Error::Malformed("not JSON".to_owned()))
        }
        401 if by_program => Err(Error::Desktop(DesktopFault::Token)),
        401 => Err(Error::Disconnected),
        429 => Err(too_many()),
        503 | 504 => Err(Error::TimedOut),
        502 => Err(Error::ConnectionLost),
        _ => Err(refusal(
            status,
            said.as_deref().unwrap_or("no reason given"),
        )),
    }
}

/// A refusal under the code Trader Workstation has for it, which the venue knows.
fn refusal(status: u16, said: &str) -> Error {
    let lower = said.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let code = if any(&["no data"]) {
        162
    } else if any(&["subscri", "permission", "entitle"]) {
        354
    } else if any(&[
        "no contract",
        "unknown contract",
        "invalid conid",
        "no symbol",
    ]) {
        200
    } else if any(&["too many requests"]) {
        return too_many();
    } else {
        i32::from(status)
    };
    Error::Refused {
        code,
        message: said.chars().take(200).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn the_pace_stays_under_every_limit_however_much_is_asked() {
        let limits = Limits::default();
        let mut pace = Pace::default();
        let start = Instant::now();
        let mut now = start;
        let mut sent: Vec<(Instant, bool)> = Vec::new();
        // Everything wants history at once, for five minutes.
        while now < start + 300 * SECOND {
            let low = !sent.len().is_multiple_of(3);
            let low = low
                && pace
                    .wait(&limits, Kind::History, false, true, now)
                    .is_zero();
            let wait = pace.wait(&limits, Kind::History, false, low, now);
            if wait.is_zero() {
                pace.sent(Kind::History, false, low, now);
                sent.push((now, low));
            } else {
                now += wait.min(limits.gap);
            }
        }
        assert!(
            sent.len() >= 150,
            "and the allowance is used: {}",
            sent.len()
        );
        for (at, (moment, _)) in sent.iter().enumerate() {
            let within = |by: Duration| {
                sent[at..]
                    .iter()
                    .take_while(|(later, _)| later.duration_since(*moment) < by)
                    .collect::<Vec<_>>()
            };
            assert!(within(60 * SECOND).len() <= 40);
            assert!(within(60 * SECOND).iter().filter(|(_, low)| *low).count() <= 25);
            assert!(within(SECOND).len() <= 8);
        }
        // Prices have a place of their own: a spent minute of history does not hold them.
        pace.sent(Kind::History, false, false, now);
        assert!(pace.wait(&limits, Kind::Snapshot, true, false, now) <= limits.gap);
        pace.sent(Kind::Snapshot, true, false, now);
        assert_eq!(pace.wait(&limits, Kind::Snapshot, true, false, now), SECOND);
        pace.sent(Kind::Scan, false, false, now);
        assert_eq!(pace.wait(&limits, Kind::Scan, false, false, now), SECOND);
    }

    #[test]
    fn each_refusal_for_pace_in_a_row_pauses_everything_for_longer() {
        let limits = Limits::default();
        let mut pace = Pace::default();
        let mut now = Instant::now();
        for seconds in [60, 120, 300, 600, 900, 900] {
            pace.refused(&limits, now);
            for kind in [Kind::Lookup, Kind::Snapshot, Kind::History, Kind::Upkeep] {
                let wait = pace.wait(&limits, kind, false, false, now);
                assert_eq!(wait, seconds * SECOND, "{kind:?}");
            }
            now += seconds * SECOND;
            assert!(
                pace.wait(&limits, Kind::Lookup, false, false, now)
                    .is_zero()
            );
        }
        pace.answered();
        pace.refused(&limits, now);
        assert_eq!(pace.pause_left(now), 60 * SECOND);
    }

    #[test]
    fn live_prices_go_first_then_the_focused_chart_and_waiting_lifts_the_rest() {
        let now = Instant::now() + 60 * SECOND;
        let job = |ticker: &str, urgency, live, waited: u64| Job {
            endpoint: Endpoint::AuthStatus,
            urgency,
            live,
            ticker: ticker.to_owned(),
            since: now - Duration::from_secs(waited),
            slot: Arc::default(),
        };
        let mut jobs = [
            job("SPARK", Urgency::Background, false, 1),
            job("STUDY", Urgency::Study, false, 2),
            job("SECOND", Urgency::Shown, false, 1),
            job("FIRST", Urgency::Shown, false, 2),
            job("FOCUS", Urgency::Shown, false, 0),
            job("LONG", Urgency::Background, false, 16),
            job("LIVE", Urgency::Shown, true, 0),
        ];
        jobs.sort_by_key(|job| job.rank("FOCUS", now));
        let order: Vec<_> = jobs.iter().map(|job| job.ticker.as_str()).collect();
        assert_eq!(
            order,
            ["LIVE", "FOCUS", "LONG", "FIRST", "SECOND", "STUDY", "SPARK"]
        );
    }

    #[test]
    fn every_way_the_program_and_ibkr_say_no_is_told_apart() {
        let read = |status, body: Value| meaning(status, body.to_string().as_bytes()).unwrap_err();
        let refused = |code, message: &str| Error::Refused {
            code,
            message: message.to_owned(),
        };
        let ours = json!({"error":"Missing or invalid bearer token","source":"proxy","status":401});
        assert_eq!(read(401, ours), Error::Desktop(DesktopFault::Token));
        let theirs = json!({"title":"Unauthorized","detail":"not authenticated","status":401});
        assert_eq!(read(401, theirs), Error::Disconnected);
        assert_eq!(read(429, json!({"error":"Too Many Requests"})), too_many());
        for status in [503, 504] {
            let body = json!({"error":"x","source":"transport"});
            assert_eq!(read(status, body), Error::TimedOut);
        }
        assert_eq!(read(502, json!({"source":"proxy"})), Error::ConnectionLost);
        for (status, body, expected) in [
            (500, json!({"error":"Chart data unavailable: No data"}), 162),
            (400, json!({"error":"No market data permissions"}), 354),
            (400, json!({"detail":"No Contract Found"}), 200),
            (500, json!({"error":"Bad period"}), 500),
            (200, json!({"error":"no data"}), 162),
        ] {
            let error = read(status, body);
            assert!(
                matches!(error, Error::Refused { code, .. } if code == expected),
                "{error:?}"
            );
        }
        assert_eq!(read(500, json!([])), refused(500, "no reason given"));
        assert_eq!(
            meaning(200, b"<html>secret</html>").unwrap_err(),
            Error::Malformed("not JSON".to_owned())
        );
        assert_eq!(meaning(200, b"").unwrap(), Value::Null);
    }

    #[test]
    fn both_documented_forms_of_the_session_are_read() {
        let flat = json!({"authenticated":true,"competing":false,"connected":true});
        assert_eq!(standing(&flat), Ok((true, false)));
        let nested = json!({"success":{"value":{"authenticated":false,"competing":true}}});
        assert_eq!(standing(&nested), Ok((false, true)));
        assert!(standing(&json!({})).is_err());
    }
}
