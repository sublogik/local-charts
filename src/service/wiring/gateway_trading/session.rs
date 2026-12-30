//! The reader's life: find the program, connect, read every list, keep them current, and let go of
//! everything at the first sign that something was missed.
//!
//! One connection is one [`Live`]. It ends at the first loss and is never repaired: the next one has
//! a new generation number and an empty book, so nothing of an older login or an older list can be
//! mixed in. The endpoint is found once and kept; the session never looks for the program at another
//! one by itself.
//!
//! [`Session::step`] does what can be done now and returns. It is told the time, so its rules are
//! tested without waiting.

use super::door::{ApiSettings, Door, Failure, Feed, Heard, Link, Program};
use super::rounds::{self, Change, Key, Pace};
use super::{convert, watch::Watched};
use crate::trading::ibkr::book::{Book, Mark};
use crate::trading::ibkr::event::{Event, OrderNews};
use crate::trading::ibkr::port::{INTEREST_STANDS, Interest};
use crate::trading::ibkr::snapshot::{LostReason, Presence, ReadOnlyReason, Snapshot, State};
use crate::trading::ibkr::standing::AccountId;
use ibapi::accounts::{AccountSummaryResult, AccountUpdateMulti, PnL, PnLSingle, PositionUpdate};
use ibapi::notices::{DroppedFrame, NoticeEvent};
use ibapi::orders::{CompletedOrder, Executions, OrderUpdate, Orders};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// How often a program that is not there is looked for.
const LOOK_FOR_IT: Duration = Duration::from_secs(30);
/// The first and the longest pause before a lost connection is tried again.
const RETRY: (Duration, Duration) = (Duration::from_secs(2), Duration::from_secs(30));
/// A program whose link to IBKR is down says when it is back. This is for the case it does not.
const DARK_AT_MOST: Duration = Duration::from_secs(60);
/// A list that is not complete by then will not be.
const LIST_WITHIN: Duration = Duration::from_secs(30);
/// The same for order lists while the program only allows reading, which it may answer with a
/// question on its own screen.
const REFUSAL_WITHIN: Duration = Duration::from_secs(10);
/// A finished order can take a moment to reach the list of completed ones.
const COMPLETED_AGAIN: Duration = Duration::from_secs(1);
/// How long a quiet connection is believed.
const BEAT: Duration = Duration::from_secs(15);
/// How often the lists are read again: with the orders on screen, with any page, and with none.
const REFRESH: (Duration, Duration, Duration) = (
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(60),
);
/// A changed position means an order was filled, perhaps by another program.
const REFRESH_SOON: Duration = Duration::from_millis(500);
/// Trader Workstation can keep a week of executions; IB Gateway keeps today's. Asking for a week
/// costs nothing, and a program that refuses is asked for its own default.
const DAYS_BACK: i32 = 7;
/// IBKR's refusal of an account request while its own link is down.
const NO_ACCOUNT_DATA: i32 = 2151;

#[derive(Clone, Copy, Debug)]
pub(super) struct Now {
    pub(super) at: Instant,
    pub(super) ms: i64,
}

pub(super) struct Session {
    door: Box<dyn Door>,
    phase: Phase,
    snapshot: Snapshot,
    interest: Interest,
    interest_since: Option<Instant>,
    /// Failed connections since the last good one.
    failures: u32,
}

enum Phase {
    /// No program found yet, or none to be looked for again before then.
    Seeking(Option<Instant>),
    /// Not connected; the next try is then.
    Away(Instant),
    /// Connected to a program that lost its own link: kept only to hear when it is back, while its
    /// streams end one by one.
    Dark {
        live: Box<Live>,
        seen: Link,
        until: Instant,
    },
    Up(Box<Live>),
}

/// One connection. The program stands first, so that its socket is closed before the streams end:
/// each of them would send its cancel at that moment, dozens at once.
struct Live {
    program: Box<dyn Program>,
    step: Step,
    order_events: Box<dyn Feed<OrderUpdate>>,
    positions: Option<Box<dyn Feed<PositionUpdate>>>,
    values: BTreeMap<(AccountId, bool), Watched<AccountUpdateMulti>>,
    summary: Option<Watched<AccountSummaryResult>>,
    account_results: BTreeMap<AccountId, Watched<PnL>>,
    /// The positions whose results are followed, and since when.
    position_results: BTreeMap<Key, Watched<PnLSingle>>,
    followed: BTreeMap<Key, Instant>,
    /// When the results of a position were last asked for.
    served: BTreeMap<Key, Instant>,
    pace: Pace,
    book: Book,
    link: Link,
    accounts: Vec<AccountId>,
    settings: ApiSettings,
    orders_refused: bool,
    positions_read: bool,
    /// Every list was read once to its end.
    confirmed: bool,
    /// When the last whole round of lists ended, until the snapshot says so.
    round_done_ms: Option<i64>,
    asked: Option<Now>,
    answered: Instant,
    refresh_at: Instant,
    days: Option<i32>,
}

enum Step {
    Settings,
    Open(Box<dyn Feed<Orders>>, Vec<OrderNews>, Mark),
    Completed(Box<dyn Feed<CompletedOrder>>, Vec<OrderNews>, Mark),
    Positions,
    Fills(Box<dyn Feed<Executions>>),
    /// Before the completed orders are read a second time.
    Pause(Instant),
    CompletedAgain(Box<dyn Feed<CompletedOrder>>, Vec<OrderNews>, Mark),
    Rest,
}

/// How a step ended.
type Go<T> = Result<T, Failure>;

impl Session {
    pub(super) fn new(door: Box<dyn Door>, revision: u64, generation: u64) -> Self {
        Self {
            door,
            phase: Phase::Seeking(None),
            snapshot: Snapshot {
                revision,
                generation,
                state: State::Connecting,
                ..Snapshot::default()
            },
            interest: Interest::default(),
            interest_since: None,
            failures: 0,
        }
    }

    pub(super) fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub(super) fn set_interest(&mut self, interest: Interest, since: Instant) {
        self.interest = interest;
        self.interest_since = Some(since);
    }

    /// The person wants to know now: a wait is cut short, and lists that were refused are asked for
    /// again on a new connection.
    pub(super) fn look_again(&mut self, now: Now) {
        self.failures = 0;
        match &mut self.phase {
            Phase::Up(live) if live.confirmed && !live.orders_refused && live.settings_known() => {
                live.refresh_at = now.at;
            }
            Phase::Up(live) if !live.confirmed => {}
            Phase::Seeking(at) => *at = None,
            _ => self.phase = Phase::Away(now.at),
        }
    }

    pub(super) fn follow(&mut self, now: Now) {
        if let Some(elsewhere) = self.snapshot.elsewhere.take() {
            self.snapshot.endpoint = Some(elsewhere);
            self.failures = 0;
            self.phase = Phase::Away(now.at);
        }
    }

    /// Does what can be done now. `publish` is called with each new snapshot, and before every wait
    /// for an answer. Returns how long nothing new needs to be done.
    pub(super) fn step(&mut self, now: Now, publish: &mut dyn FnMut(&Snapshot)) -> Duration {
        if self
            .interest_since
            .is_some_and(|since| now.at.saturating_duration_since(since) > INTEREST_STANDS)
        {
            self.interest = Interest::default();
            self.interest_since = None;
        }
        match std::mem::replace(&mut self.phase, Phase::Seeking(None)) {
            Phase::Seeking(Some(at)) if at > now.at => {
                self.phase = Phase::Seeking(Some(at));
                return at - now.at;
            }
            Phase::Seeking(_) => match self.door.find() {
                Some(endpoint) => {
                    self.snapshot.endpoint = Some(endpoint);
                    self.snapshot.presence = Presence::Found;
                    self.connect(now, publish);
                }
                None => {
                    self.phase = Phase::Seeking(Some(now.at + LOOK_FOR_IT));
                    self.snapshot.presence = Presence::Absent;
                    self.set_state(State::Lost(LostReason::NotRunning), publish);
                }
            },
            Phase::Away(at) if at > now.at => {
                self.phase = Phase::Away(at);
                return at - now.at;
            }
            Phase::Away(_) => self.connect(now, publish),
            Phase::Dark {
                mut live,
                seen,
                until,
            } => {
                let link = live.program.link();
                if !live.program.is_connected()
                    || !link.down
                    || link.epoch != seen.epoch
                    || until <= now.at
                {
                    drop(live);
                    self.connect(now, publish);
                } else {
                    let ending = live.end_one(now.at);
                    self.phase = Phase::Dark { live, seen, until };
                    return Duration::from_millis(if ending { 100 } else { 500 });
                }
            }
            Phase::Up(mut live) => {
                let mut is_ending = false;
                let went = live.drive(now, &self.interest, &mut |asking| {
                    self.snapshot.asking_since_ms = asking;
                    self.snapshot.revision += 1;
                    publish(&self.snapshot);
                });
                match went {
                    Ok(()) => {
                        if live.confirmed {
                            self.failures = 0;
                        }
                        is_ending = !self.interest.showing && live.has_results();
                        if live.write(&mut self.snapshot) {
                            self.snapshot.revision += 1;
                            publish(&self.snapshot);
                        }
                        self.phase = Phase::Up(live);
                    }
                    Err(why) => {
                        // What was heard up to here is still true and worth keeping.
                        live.write(&mut self.snapshot);
                        self.lose(why, Some(live), now, publish);
                    }
                }
                if is_ending {
                    return Duration::from_millis(100);
                }
            }
        }
        if self.interest.showing {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(250)
        }
    }

    fn connect(&mut self, now: Now, publish: &mut dyn FnMut(&Snapshot)) {
        let Some(endpoint) = self.snapshot.endpoint.clone() else {
            self.phase = Phase::Seeking(None);
            return;
        };
        self.set_state(State::Connecting, publish);
        self.snapshot.generation += 1;
        match self
            .door
            .open(&endpoint)
            .and_then(|program| Live::new(program, now))
        {
            Ok(live) => {
                self.snapshot.elsewhere = None;
                self.snapshot.accounts = live.accounts.clone();
                // Nothing of the connection before is shown as this one's.
                let empty = Snapshot::default();
                self.snapshot.positions = empty.positions;
                self.snapshot.orders = empty.orders;
                self.snapshot.orders_refused = false;
                self.snapshot.fills = empty.fills;
                self.snapshot.figures = empty.figures;
                self.snapshot.asking_since_ms = None;
                self.phase = Phase::Up(Box::new(live));
                self.set_state(State::Confirming, publish);
            }
            Err(why) => self.lose(why, None, now, publish),
        }
    }

    /// Ends the connection. The lists stay in the snapshot, which says they are old.
    fn lose(
        &mut self,
        why: Failure,
        live: Option<Box<Live>>,
        now: Now,
        publish: &mut dyn FnMut(&Snapshot),
    ) {
        self.failures += 1;
        let pause = (RETRY.0 * 2u32.saturating_pow(self.failures.min(8) - 1)).min(RETRY.1);
        self.phase = Phase::Away(now.at + pause);
        let mut reason = match why {
            Failure::NotRunning => LostReason::NotRunning,
            Failure::NotAllowed => LostReason::NotAllowed,
            Failure::IdTaken => LostReason::IdTaken,
            Failure::NoAccounts => LostReason::NoAccounts,
            Failure::LinkDown | Failure::Refused(NO_ACCOUNT_DATA) => LostReason::LinkDown,
            Failure::Silent => LostReason::Silent,
            Failure::Broken | Failure::Refused(_) | Failure::Unsupported => LostReason::Broken,
        };
        if reason == LostReason::LinkDown
            && let Some(live) = live
        {
            let seen = live.program.link();
            if seen.down && live.program.is_connected() {
                self.phase = Phase::Dark {
                    live,
                    seen,
                    until: now.at + DARK_AT_MOST,
                };
            }
        }
        if reason == LostReason::NotRunning
            && let Some(elsewhere) = self.door.known()
            && Some(&elsewhere) != self.snapshot.endpoint.as_ref()
        {
            self.snapshot.elsewhere = Some(elsewhere);
            reason = LostReason::Moved;
        }
        self.snapshot.asking_since_ms = None;
        self.set_state(State::Lost(reason), publish);
    }

    fn set_state(&mut self, state: State, publish: &mut dyn FnMut(&Snapshot)) {
        self.snapshot.state = state;
        self.snapshot.revision += 1;
        publish(&self.snapshot);
    }
}

impl Live {
    fn new(program: Box<dyn Program>, now: Now) -> Go<Self> {
        let link = program.link();
        if link.down {
            return Err(Failure::LinkDown);
        }
        let mut accounts: Vec<AccountId> = program
            .accounts()
            .iter()
            .map(|number| AccountId::new(number))
            .filter(|account| !account.is_empty())
            .collect();
        accounts.sort();
        accounts.dedup();
        // First of all, so that nothing that happens while the lists are read is missed.
        let order_events = program.order_events()?;
        Ok(Self {
            step: Step::Settings,
            order_events,
            positions: None,
            values: BTreeMap::new(),
            summary: None,
            account_results: BTreeMap::new(),
            position_results: BTreeMap::new(),
            followed: BTreeMap::new(),
            served: BTreeMap::new(),
            pace: Pace::default(),
            program,
            book: Book::default(),
            link,
            accounts,
            settings: ApiSettings::default(),
            orders_refused: false,
            positions_read: false,
            confirmed: false,
            round_done_ms: None,
            asked: None,
            answered: now.at,
            refresh_at: now.at,
            days: Some(DAYS_BACK),
        })
    }

    fn has_results(&self) -> bool {
        !self.account_results.is_empty() || !self.position_results.is_empty()
    }

    /// Ends one stream of figures if a message may go now; whether any is left.
    fn end_one(&mut self, now: Instant) -> bool {
        if self.pace.is_free(now) {
            let positions = self.positions.take().is_some();
            let ended = positions
                || pop(&mut self.position_results)
                || pop(&mut self.account_results)
                || pop(&mut self.values)
                || self.summary.take().is_some();
            if ended {
                self.pace.sent(now);
            }
            return ended;
        }
        true
    }

    fn settings_known(&self) -> bool {
        self.settings.read_only.is_some() && self.settings.resends_orders.is_some()
    }

    fn state(&self) -> State {
        if !self.confirmed {
            return State::Confirming;
        }
        if self.settings.read_only == Some(true) {
            State::ReadOnly(ReadOnlyReason::ReadOnlyApi)
        } else if self.settings.resends_orders == Some(true) {
            State::ReadOnly(ReadOnlyReason::ResendsOrders)
        } else if !self.settings_known() {
            State::ReadOnly(ReadOnlyReason::SettingsUnknown)
        } else if self.orders_refused {
            State::ReadOnly(ReadOnlyReason::OrdersRefused)
        } else {
            State::Ready
        }
    }

    /// Brings the snapshot up to date; whether anything in it changed.
    fn write(&mut self, snapshot: &mut Snapshot) -> bool {
        let changed = self.book.take_changed();
        if changed.orders || changed.fills {
            snapshot.orders = self.book.orders();
            snapshot.fills = self.book.fills();
            snapshot.fills_revision += 1;
        }
        if changed.positions {
            snapshot.positions = self.book.positions();
        }
        if changed.figures {
            snapshot.figures = self.book.figures();
        }
        let asking = self.asked.map(|asked| asked.ms);
        let state = self.state();
        let other = snapshot.state != state
            || snapshot.asking_since_ms != asking
            || snapshot.orders_refused != self.orders_refused;
        snapshot.state = state;
        snapshot.asking_since_ms = asking;
        snapshot.orders_refused = self.orders_refused;
        let round = self.round_done_ms.take();
        snapshot.confirmed_ms = round.or(snapshot.confirmed_ms);
        changed.any() || other || round.is_some()
    }

    fn drive(
        &mut self,
        now: Now,
        interest: &Interest,
        waiting: &mut dyn FnMut(Option<i64>),
    ) -> Go<()> {
        self.check_link()?;
        if self.accounts.is_empty() {
            return Err(Failure::NoAccounts);
        }
        self.hear_streams(now)?;
        loop {
            let step = std::mem::replace(&mut self.step, Step::Rest);
            let (next, moved) = self.advance(step, now, interest, waiting)?;
            self.step = next;
            if !moved {
                break;
            }
        }
        if self.confirmed {
            self.hear_figures(now);
            self.book.believe_blanks(now.ms);
            if self.pace.is_free(now.at) && self.change_streams(now, interest) {
                self.pace.sent(now.at);
            }
            if self.asked.is_none() && now.at.saturating_duration_since(self.answered) >= BEAT {
                waiting(Some(now.ms));
                self.program.is_answering()?;
                waiting(None);
                self.answered = now.at;
            }
        }
        // What came in while the lists were read may have been the news that the link is gone.
        self.check_link()
    }

    fn check_link(&mut self) -> Go<()> {
        while let Some(notice) = self.program.notice() {
            match notice {
                // The link itself is read below, from the state these notices are counted in.
                NoticeEvent::Notice(_) => {}
                NoticeEvent::Gap(_)
                | NoticeEvent::DroppedFrame(DroppedFrame::DecodeFailed { .. }) => {
                    return Err(Failure::Broken);
                }
                NoticeEvent::DroppedFrame(_) => {}
            }
        }
        let link = self.program.link();
        if link.down || link.epoch != self.link.epoch {
            return Err(Failure::LinkDown);
        }
        if !self.program.is_connected() {
            return Err(Failure::NotRunning);
        }
        Ok(())
    }

    /// An account IBKR did not list belongs to nobody here.
    fn is_ours(&self, account: &AccountId) -> bool {
        self.accounts.contains(account)
    }

    fn hear(&mut self, event: Event, now: Now) {
        let ours = match &event {
            Event::Order(news) => self.is_ours(&news.account),
            Event::Execution(news) => self.is_ours(&news.account),
            Event::Position(news) => self.is_ours(&news.account),
            Event::Value(news) => self.is_ours(&news.account),
            Event::Status(_)
            | Event::Cost(_)
            | Event::AccountResults(..)
            | Event::PositionResults(..) => true,
        };
        if ours {
            self.book.hear(event, now.ms);
        }
    }

    fn hear_streams(&mut self, now: Now) -> Go<()> {
        loop {
            match self.order_events.hear() {
                Heard::Row(update) => {
                    if let Some(event) = convert::update(&update) {
                        self.hear(event, now);
                    }
                }
                Heard::Quiet => break,
                Heard::End => return Err(Failure::Broken),
                Heard::Failed(why) => return Err(why),
            }
        }
        let Some(mut feed) = self.positions.take() else {
            return Ok(());
        };
        loop {
            match feed.hear() {
                Heard::Row(PositionUpdate::Position(position)) => {
                    self.hear(Event::Position(Box::new(convert::position(&position))), now);
                    if self.confirmed {
                        self.refresh_at = self.refresh_at.min(now.at + REFRESH_SOON);
                    }
                }
                Heard::Row(PositionUpdate::End) => self.positions_read = true,
                Heard::Quiet => break,
                Heard::End => return Err(Failure::Broken),
                Heard::Failed(why) => return Err(why),
            }
        }
        self.positions = Some(feed);
        Ok(())
    }

    fn ask(&mut self, now: Now) {
        self.asked = Some(now);
    }

    fn answer(&mut self, now: Now) {
        self.asked = None;
        self.answered = now.at;
    }

    /// Whether the question now open has waited too long: an error, or for a list of orders a
    /// program that only lets itself be read may just as well keep to itself, `true`.
    fn waited(&self, now: Now, orders: bool) -> Go<bool> {
        let waited = self.asked.map_or(Duration::ZERO, |asked| {
            now.at.saturating_duration_since(asked.at)
        });
        if orders && self.settings.read_only == Some(true) && waited >= REFUSAL_WITHIN {
            return Ok(true);
        }
        if waited >= LIST_WITHIN {
            return Err(Failure::Silent);
        }
        Ok(false)
    }

    /// The next step, and whether it can be gone on with at once.
    fn advance(
        &mut self,
        step: Step,
        now: Now,
        interest: &Interest,
        waiting: &mut dyn FnMut(Option<i64>),
    ) -> Go<(Step, bool)> {
        match step {
            Step::Settings => {
                waiting(Some(now.ms));
                self.settings = match self.program.settings() {
                    Ok(settings) => settings,
                    Err(Failure::Refused(_) | Failure::Unsupported | Failure::Silent) => {
                        ApiSettings::default()
                    }
                    Err(why) => return Err(why),
                };
                waiting(None);
                Ok((self.ask_open(now)?, true))
            }
            Step::Open(mut feed, mut rows, mark) => {
                match collect(&mut *feed, |row| convert::listed(&row, &mut rows)) {
                    List::More if !self.waited(now, true)? => {
                        Ok((Step::Open(feed, rows, mark), false))
                    }
                    List::Done => {
                        self.answer(now);
                        rows.retain(|row| self.accounts.contains(&row.account));
                        self.book.open_listed(rows, mark, now.ms);
                        Ok((self.ask_completed(now)?, true))
                    }
                    List::More | List::Failed(Failure::Refused(_) | Failure::Unsupported) => {
                        self.refuse_orders(now)
                    }
                    List::Failed(why) => Err(why),
                }
            }
            Step::Completed(feed, rows, mark) => self.completed(feed, rows, mark, false, now),
            Step::CompletedAgain(feed, rows, mark) => self.completed(feed, rows, mark, true, now),
            Step::Positions => {
                if self.positions.is_none() {
                    self.ask(now);
                    self.positions = Some(self.program.positions()?);
                    self.hear_streams(now)?;
                }
                if !self.positions_read {
                    self.waited(now, false)?;
                    return Ok((Step::Positions, false));
                }
                self.answer(now);
                Ok((self.ask_fills(now)?, true))
            }
            Step::Fills(mut feed) => {
                let mut events = Vec::new();
                let list = collect(&mut *feed, |row| events.extend(convert::executed(&row)));
                for event in events {
                    self.hear(event, now);
                }
                match list {
                    List::More if !self.waited(now, true)? => Ok((Step::Fills(feed), false)),
                    List::Done => {
                        self.answer(now);
                        Ok((self.after_fills(now), true))
                    }
                    List::Failed(Failure::Refused(_) | Failure::Unsupported)
                        if self.days.is_some() =>
                    {
                        self.days = None;
                        Ok((self.ask_fills(now)?, true))
                    }
                    List::More | List::Failed(Failure::Refused(_) | Failure::Unsupported) => {
                        self.orders_refused = true;
                        self.answer(now);
                        Ok((self.after_fills(now), true))
                    }
                    List::Failed(why) => Err(why),
                }
            }
            Step::Pause(until) => {
                if until > now.at {
                    return Ok((Step::Pause(until), false));
                }
                self.ask(now);
                let mark = self.book.mark();
                Ok(match self.program.completed_orders() {
                    Ok(feed) => (Step::CompletedAgain(feed, Vec::new(), mark), true),
                    Err(why) => return Err(why),
                })
            }
            Step::Rest => {
                let every = if interest.orders {
                    REFRESH.0
                } else if interest.showing {
                    REFRESH.1
                } else {
                    REFRESH.2
                };
                // A page that opens does not wait for the slower pace it opened under.
                self.refresh_at = self.refresh_at.min(now.at + every);
                if self.refresh_at > now.at {
                    return Ok((Step::Rest, false));
                }
                self.refresh_at = now.at + every;
                if self.orders_refused {
                    return Ok((self.ask_fills(now)?, true));
                }
                Ok((self.ask_open(now)?, true))
            }
        }
    }

    fn completed(
        &mut self,
        mut feed: Box<dyn Feed<CompletedOrder>>,
        mut rows: Vec<OrderNews>,
        mark: Mark,
        again: bool,
        now: Now,
    ) -> Go<(Step, bool)> {
        match collect(&mut *feed, |row| rows.push(convert::completed_order(&row))) {
            List::More if !self.waited(now, true)? => Ok((
                if again {
                    Step::CompletedAgain(feed, rows, mark)
                } else {
                    Step::Completed(feed, rows, mark)
                },
                false,
            )),
            List::Done => {
                self.answer(now);
                rows.retain(|row| self.accounts.contains(&row.account));
                self.book.completed_listed(rows, mark, now.ms);
                if again {
                    self.done(now);
                    return Ok((Step::Rest, false));
                }
                if self.positions_read {
                    return Ok((self.ask_fills(now)?, true));
                }
                Ok((Step::Positions, true))
            }
            List::More | List::Failed(Failure::Refused(_) | Failure::Unsupported) => {
                self.refuse_orders(now)
            }
            List::Failed(why) => Err(why),
        }
    }

    fn ask_open(&mut self, now: Now) -> Go<Step> {
        self.ask(now);
        let mark = self.book.mark();
        match self.program.open_orders() {
            Ok(feed) => Ok(Step::Open(feed, Vec::new(), mark)),
            Err(Failure::Refused(_) | Failure::Unsupported) => {
                self.refuse_orders(now).map(|(step, _)| step)
            }
            Err(why) => Err(why),
        }
    }

    fn ask_completed(&mut self, now: Now) -> Go<Step> {
        self.ask(now);
        let mark = self.book.mark();
        match self.program.completed_orders() {
            Ok(feed) => Ok(Step::Completed(feed, Vec::new(), mark)),
            Err(Failure::Refused(_) | Failure::Unsupported) => {
                self.refuse_orders(now).map(|(step, _)| step)
            }
            Err(why) => Err(why),
        }
    }

    fn ask_fills(&mut self, now: Now) -> Go<Step> {
        self.ask(now);
        match self.program.executions(self.days) {
            Err(Failure::Unsupported) if self.days.take().is_some() => self.ask_fills(now),
            asked => Ok(Step::Fills(asked?)),
        }
    }

    /// The program keeps its orders to itself. Positions, trades and balances are still worth
    /// having; the page of orders says that it does not know.
    fn refuse_orders(&mut self, now: Now) -> Go<(Step, bool)> {
        self.orders_refused = true;
        self.answer(now);
        if self.positions_read {
            return Ok((self.ask_fills(now)?, true));
        }
        Ok((Step::Positions, true))
    }

    fn after_fills(&mut self, now: Now) -> Step {
        if self.confirmed || self.orders_refused {
            self.done(now);
            Step::Rest
        } else {
            Step::Pause(now.at + COMPLETED_AGAIN)
        }
    }

    fn done(&mut self, now: Now) {
        if !self.confirmed {
            self.refresh_at = now.at + REFRESH.0;
        }
        self.confirmed = true;
        self.book.forget_closed(now.ms);
        self.round_done_ms = Some(now.ms);
    }

    fn hear_figures(&mut self, now: Now) {
        let mut heard = Vec::new();
        let mut ended = Vec::new();
        for ((_, ledger), stream) in &mut self.values {
            stream.hear(now.at, |row| {
                if let AccountUpdateMulti::AccountMultiValue(row) = row
                    && (*ledger || !convert::is_ledger_key(&row))
                {
                    heard.push(Event::Value(convert::value(&row, *ledger)));
                }
            });
        }
        if let Some(stream) = &mut self.summary {
            stream.hear(now.at, |row| {
                if let AccountSummaryResult::Summary(row) = row {
                    heard.push(Event::Value(convert::summary(&row)));
                }
            });
        }
        for (account, stream) in &mut self.account_results {
            stream.hear(now.at, |row| {
                let results = convert::account_results(&row);
                heard.push(Event::AccountResults(account.clone(), results));
            });
            if !stream.is_open() {
                ended.push((account.clone(), None));
            }
        }
        for ((account, conid), stream) in &mut self.position_results {
            stream.hear(now.at, |row| {
                let results = convert::position_results(&row);
                heard.push(Event::PositionResults(account.clone(), *conid, results));
            });
            if !stream.is_open() {
                ended.push((account.clone(), Some(*conid)));
            }
        }
        for event in heard {
            self.hear(event, now);
        }
        for (account, conid) in ended {
            self.book.results_ended(&account, conid);
        }
    }

    /// Opens or closes the one stream of figures that matters most now; whether that was a message.
    /// The results change every second, so they are followed only while someone looks.
    fn change_streams(&mut self, now: Now, interest: &Interest) -> bool {
        // Many streams can fail during one read. Their handles each cost a
        // message to release, just as when the page that wanted them closes.
        if self
            .position_results
            .values_mut()
            .any(Watched::release_ended)
            || self
                .account_results
                .values_mut()
                .any(Watched::release_ended)
            || self.values.values_mut().any(Watched::release_ended)
            || self.summary.as_mut().is_some_and(Watched::release_ended)
        {
            return true;
        }
        let program = &self.program;
        for account in &self.accounts {
            for ledger in [true, false] {
                let stream = self.values.entry((account.clone(), ledger)).or_default();
                if stream.wants_opening(now.at) {
                    stream.open(now.at, program.values(account.number(), ledger));
                    return true;
                }
            }
        }
        let summary = self.summary.get_or_insert_default();
        if summary.wants_opening(now.at) {
            summary.open(now.at, program.summary());
            return true;
        }
        if interest.showing {
            for account in &self.accounts {
                let stream = self.account_results.entry(account.clone()).or_default();
                if stream.wants_opening(now.at) {
                    stream.open(now.at, program.account_results(account.number()));
                    return true;
                }
            }
        }
        self.change_position_results(now, interest)
            || (!interest.showing
                && self
                    .account_results
                    .pop_first()
                    .is_some_and(|(account, stream)| {
                        self.book.results_ended(&account, None);
                        stream.is_open()
                    }))
    }

    fn change_position_results(&mut self, now: Now, interest: &Interest) -> bool {
        let change = match interest.positions.as_ref().filter(|_| interest.showing) {
            Some(visible) => {
                let failed = self
                    .position_results
                    .iter()
                    .find(|(_, stream)| stream.wants_opening(now.at));
                match failed {
                    Some((key, _)) => Some(Change::Open(key.clone())),
                    None => rounds::next(
                        &visible.iter().collect(),
                        &self.book.position_keys().collect::<BTreeSet<_>>(),
                        &self.followed,
                        &self.served,
                        now.at,
                    ),
                }
            }
            None => self.followed.keys().next().cloned().map(Change::Close),
        };
        match change {
            Some(Change::Open(key)) => {
                let asked = self.program.position_results(key.0.number(), key.1);
                self.served.insert(key.clone(), now.at);
                self.followed.insert(key.clone(), now.at);
                self.position_results
                    .entry(key)
                    .or_default()
                    .open(now.at, asked);
                true
            }
            Some(Change::Close(key)) => {
                self.followed.remove(&key);
                self.book.results_ended(&key.0, Some(key.1));
                self.position_results
                    .remove(&key)
                    .is_some_and(|stream| stream.is_open())
            }
            None => false,
        }
    }
}

/// Ends the first of `streams`; whether there was one.
fn pop<K: Ord, T>(streams: &mut BTreeMap<K, Watched<T>>) -> bool {
    streams.pop_first().is_some()
}

enum List {
    More,
    Done,
    Failed(Failure),
}

fn collect<T>(feed: &mut dyn Feed<T>, mut row: impl FnMut(T)) -> List {
    loop {
        match feed.hear() {
            Heard::Row(heard) => row(heard),
            Heard::Quiet => return List::More,
            Heard::End => return List::Done,
            Heard::Failed(why) => return List::Failed(why),
        }
    }
}
