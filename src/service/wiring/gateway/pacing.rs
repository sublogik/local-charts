//! The one queue every history request of the connection passes: which goes next, how fast, and
//! how many may be open.
//!
//! Interactive Brokers lifted its fixed history limits for bars of a minute and longer, the only
//! ones the adapter asks for. It still slows a client that asks for too much, may disconnect it,
//! and allows 50 open history requests:
//! <https://interactivebrokers.github.io/tws-api/historical_limitations.html> and
//! <https://www.interactivebrokers.com/docs/tws-api/doc/md/market-data-limitations>. No figure is
//! given for "too much", so the rate here is a choice. It holds while Interactive Brokers keeps
//! up, falls at once to what it was before when it refuses or stops answering, and returns in steps.
//! Other programs share the same allowance, so both figures stay well under what is documented.

use crate::service::work_queue::Urgency;
use local_charts_market::ports::gateway::Error;
use local_charts_market_core::{Timeframe, lock::lock};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// One ten-chart layout and two immediate switches.
const BURST: u32 = 12;
/// Ten requests a second: a fifth of the 50 messages a second the program takes in all.
const SPACING: Duration = Duration::from_millis(100);
/// The rate after a refusal, until it has proved itself again.
const SLOW_SPACING: Duration = Duration::from_millis(450);
const SLOWEST_SPACING: Duration = Duration::from_millis(1_800);
/// Sends of the burst that only what a person waits to see may use.
const RESERVED: u32 = 4;
/// How long the slow rate must hold before a step back towards [`SPACING`].
const STEP_AFTER: Duration = Duration::from_secs(30);
/// How long a refusal stops history. No recovery time is published. Fifteen seconds is the longest
/// short window among the published rules (identical requests).
const PAUSE: Duration = Duration::from_secs(15);
const LONGEST_PAUSE: Duration = Duration::from_secs(120);
/// Requests that wait longer count as one class more urgent, and again after as long, so nothing
/// waits for ever behind what keeps arriving.
const AGES_AFTER: Duration = Duration::from_secs(5);
/// Charts that keep coming use up the whole rate, which would leave a page behind for ever. After
/// this long they wait for it, less than half a second.
const OVERDUE: Duration = Duration::from_secs(30);
/// This many different markets in a row without an answer is Interactive Brokers falling behind.
/// Fewer can be stocks that never answer for the years before they were listed.
const SILENT_MARKETS: usize = 3;

const CONTRACT_WINDOW: Duration = Duration::from_secs(2);
// Large bars only. A three-interval layout with monthly studies uses seven
// windows. Limit each interval to five and the whole contract to eight.
const CONTRACT_MAX: usize = 8;
const INTERVAL_MAX: usize = 5;
/// Matching windows of one contract.
const REPEAT_SPACING: Duration = Duration::from_millis(450);
/// A distinct older page can follow the current page promptly. Give sibling
/// studies time to coalesce their largest windows before sending a request.
const PAGE_SPACING: Duration = Duration::from_millis(100);

/// How many history requests may be open beside the kept streams, so that a page can always be
/// asked for. With the 40 streams kept at most that is 46 of the 50 documented: 4 are left to
/// other programs, or more when lines are reserved for them.
const OPEN_FOR_PAGES: usize = 6;
/// Of all that may be open, how many only what a person waits to see may use.
const OPEN_RESERVED: usize = 4;

/// How many live prices may be held open when `reserved_lines` are left to another app on the
/// account: of the 100 market data lines it usually has, never more than 40.
pub(super) fn line_limit(reserved_lines: usize) -> usize {
    40_usize.saturating_sub(reserved_lines / 2).clamp(10, 40)
}

/// How many requests may be open when `reserved_lines` are left to another app on the account.
pub(super) fn open_limit(reserved_lines: usize) -> usize {
    kept_limit(reserved_lines) + OPEN_FOR_PAGES
}

/// How many of them may be kept streams: as many as live prices.
pub(super) fn kept_limit(reserved_lines: usize) -> usize {
    line_limit(reserved_lines)
}

/// What a request is, as far as its turn depends on it.
#[derive(Clone, Copy)]
pub(super) struct Ask<'a> {
    pub(super) ticker: &'a str,
    pub(super) length: Timeframe,
    pub(super) end: Option<i64>,
    /// [`open_limit`] now.
    pub(super) limit: usize,
}

struct Waiting {
    id: u64,
    since: Instant,
    urgency: Urgency,
    ticker: String,
    length: Timeframe,
    end: Option<i64>,
}

impl Waiting {
    /// Lower goes first.
    fn rank(&self, now: Instant) -> u32 {
        let aged = now.saturating_duration_since(self.since).as_secs() / AGES_AFTER.as_secs();
        (self.urgency as u32).saturating_sub(u32::try_from(aged).unwrap_or(u32::MAX))
    }
}

struct History {
    /// Cost one `spacing` per send. Once idle, unused credit stops at the burst.
    refilled: Option<Instant>,
    spacing: Duration,
    /// When `spacing` last changed.
    stepped: Option<Instant>,
    /// Refusals since the rate was last whole.
    strikes: u32,
    paused_until: Option<Instant>,
    recent: Vec<(String, Timeframe, Option<i64>, Instant)>,
    waiting: Vec<Waiting>,
    open: usize,
    /// The markets that did not answer since one last did.
    silent: Vec<String>,
    next_id: u64,
    #[cfg(test)]
    unpaced: bool,
}

impl Default for History {
    fn default() -> Self {
        Self {
            refilled: None,
            spacing: SPACING,
            stepped: None,
            strikes: 0,
            paused_until: None,
            recent: Vec::new(),
            waiting: Vec::new(),
            open: 0,
            silent: Vec::new(),
            next_id: 0,
            #[cfg(test)]
            unpaced: false,
        }
    }
}

impl History {
    fn join(&mut self, ask: Ask<'_>, urgency: Urgency, now: Instant) -> u64 {
        self.next_id += 1;
        self.waiting.push(Waiting {
            id: self.next_id,
            since: now,
            urgency,
            ticker: ask.ticker.to_owned(),
            length: ask.length,
            end: ask.end,
        });
        self.next_id
    }

    fn leave(&mut self, id: u64) {
        self.waiting.retain(|waiting| waiting.id != id);
    }

    /// Whether it is `id`'s turn: it then holds an open slot and has left the queue. Otherwise how
    /// long until that can change without another request being answered.
    fn turn(&mut self, id: u64, limit: usize, now: Instant) -> Result<(), Duration> {
        self.recover(now);
        self.recent
            .retain(|(_, _, _, at)| now.duration_since(*at) < CONTRACT_WINDOW);
        // A contract at its own limit steps aside for the others.
        let mut next: Option<&Waiting> = None;
        let mut chart: Option<&Waiting> = None;
        let mut soonest = CONTRACT_WINDOW;
        for waiting in &self.waiting {
            let wait = self.contract_wait(waiting, now);
            if !wait.is_zero() {
                soonest = soonest.min(wait);
                continue;
            }
            let goes_before = |best: &Option<&Waiting>| {
                best.is_none_or(|best| waiting.rank(now) < best.rank(now))
            };
            if goes_before(&next) {
                next = Some(waiting);
            }
            if waiting.urgency == Urgency::Shown && goes_before(&chart) {
                chart = Some(waiting);
            }
        }
        let Some(mut next) = next else {
            return Err(soonest);
        };
        // A page that waited long is first in line, but what is kept for charts stays theirs. One
        // that is overdue keeps them from the rest of the burst until its own send is earned.
        if let Err(held) = self.room(next, limit, now)
            && let Some(chart) = chart
            && (held.is_none() || now.saturating_duration_since(next.since) < OVERDUE)
        {
            next = chart;
        }
        if next.id != id {
            return Err(soonest);
        }
        if let Err(wait) = self.room(next, limit, now) {
            return Err(wait.map_or(soonest, |wait| wait.min(soonest)));
        }
        let sent = (next.ticker.clone(), next.length, next.end, now);
        self.recent.push(sent);
        self.refilled = Some(self.refilled.unwrap_or(now).max(now) + self.spacing);
        self.open += 1;
        self.leave(id);
        Ok(())
    }

    /// Whether `ask` may be sent now, by the rate and the open requests. Otherwise how long until
    /// the rate lets it, or `None` when another must be answered first.
    fn room(&self, ask: &Waiting, limit: usize, now: Instant) -> Result<(), Option<Duration>> {
        // Not its rank: waiting long only moves it up.
        let shown = ask.urgency == Urgency::Shown;
        if self.open >= limit.saturating_sub(if shown { 0 } else { OPEN_RESERVED }) {
            return Err(None);
        }
        let burst = if self.spacing > SPACING {
            1
        } else if shown {
            BURST
        } else {
            BURST - RESERVED
        };
        let wait = self.refilled.map_or(Duration::ZERO, |refilled| {
            refilled
                .saturating_duration_since(now)
                .saturating_sub(self.spacing * (burst - 1))
        });
        if wait.is_zero() {
            Ok(())
        } else {
            Err(Some(wait))
        }
    }

    /// How long `ask` waits for earlier requests of its own contract. Several timeframes of one
    /// ticker are common. Let them open together, but limit any one contract even if requests
    /// alternate feeds or intervals.
    fn contract_wait(&self, ask: &Waiting, now: Instant) -> Duration {
        let mut wait = Duration::ZERO;
        let mut count = 0;
        let mut same_interval = 0;
        for (ticker, length, end, at) in self.recent.iter().rev() {
            if *ticker != ask.ticker {
                continue;
            }
            let since = now.duration_since(*at);
            count += 1;
            if *length == ask.length {
                same_interval += 1;
                if same_interval == INTERVAL_MAX {
                    wait = wait.max(CONTRACT_WINDOW.saturating_sub(since));
                }
                let apart = if *end == ask.end {
                    REPEAT_SPACING
                } else {
                    PAGE_SPACING
                };
                wait = wait.max(apart.saturating_sub(since));
            }
            if count == CONTRACT_MAX {
                wait = wait.max(CONTRACT_WINDOW.saturating_sub(since));
                break;
            }
        }
        wait
    }

    /// A quarter faster for each [`STEP_AFTER`] without trouble.
    fn recover(&mut self, now: Instant) {
        while self.spacing > SPACING
            && let Some(stepped) = self.stepped
            && now.saturating_duration_since(stepped) >= STEP_AFTER
        {
            self.spacing = (self.spacing * 3 / 4).max(SPACING);
            self.stepped = Some(stepped + STEP_AFTER);
            if self.spacing == SPACING {
                self.strikes = 0;
                // The burst is back as a limit. Its credit has to be earned again.
                let whole = stepped + STEP_AFTER;
                let refilled = self.refilled.map_or(whole, |refilled| refilled.max(whole));
                self.refilled = Some(refilled + SPACING * (BURST - 1));
            }
        }
    }

    fn slow_down(&mut self, spacing: Duration, from: Instant) {
        self.spacing = self.spacing.max(spacing);
        // Never earlier: trouble during a pause does not count the pause as recovery.
        self.stepped = Some(self.stepped.map_or(from, |stepped| stepped.max(from)));
        self.refilled = Some(self.refilled.map_or(from, |refilled| refilled.max(from)));
    }

    /// Interactive Brokers refused for pacing. Answers sent before the first refusal arrived are
    /// part of the same one.
    fn refused(&mut self, now: Instant) -> Instant {
        if let Some(until) = self.paused_until.filter(|until| *until > now) {
            return until;
        }
        self.recover(now);
        let doubled = 1 << self.strikes.min(8);
        self.strikes += 1;
        let until = now + (PAUSE * doubled).min(LONGEST_PAUSE);
        self.paused_until = Some(until);
        self.refilled = None;
        self.slow_down((SLOW_SPACING * doubled).min(SLOWEST_SPACING), until);
        until
    }

    /// The program takes no more messages of any kind for now. The whole pause counts from here,
    /// also when history is already paused.
    fn overloaded(&mut self, now: Instant) -> Instant {
        let until = self.refused(now).max(now + PAUSE);
        self.paused_until = Some(until);
        self.slow_down(self.spacing, until);
        until
    }

    fn answered(&mut self) {
        self.silent.clear();
    }

    fn unanswered(&mut self, ticker: &str, now: Instant) {
        if !self.silent.iter().any(|silent| silent == ticker) {
            self.silent.push(ticker.to_owned());
        }
        if self.silent.len() >= SILENT_MARKETS {
            self.silent.clear();
            self.slow_down(SLOW_SPACING, now);
        }
    }
}

#[derive(Default)]
struct Shared {
    history: Mutex<History>,
    /// A slot was freed, a turn was taken or a pause began.
    changed: Condvar,
}

#[derive(Default, Clone)]
pub(super) struct Pacing(Arc<Shared>);

/// One open history request. A kept stream holds it until it is cancelled.
pub(super) struct Slot(Pacing);

impl Drop for Slot {
    fn drop(&mut self) {
        lock(&self.0.0.history).open -= 1;
        self.0.0.changed.notify_all();
    }
}

/// Leaves the queue however the wait ends.
struct Place<'a>(&'a Pacing, u64);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        lock(&self.0.0.history).leave(self.1);
        self.0.0.changed.notify_all();
    }
}

impl History {
    /// How many requests for different charts could be sent at `now` without one waiting, behind
    /// those that wait already. `limit` is [`open_limit`] now.
    fn spare(&mut self, limit: usize, now: Instant) -> usize {
        self.recover(now);
        if self.paused_until.is_some_and(|until| until > now) {
            // Nothing waits now: what is asked is refused at once, with the reason.
            return BURST as usize;
        }
        let owed = self
            .refilled
            .map_or(Duration::ZERO, |end| end.saturating_duration_since(now));
        let sends = if self.spacing == SPACING {
            BURST.saturating_sub(owed.as_nanos().div_ceil(SPACING.as_nanos()) as u32)
        } else if owed.is_zero() && self.waiting.is_empty() {
            // The slow rate has no burst to keep a part of. While nothing waits there is room.
            BURST
        } else {
            0
        };
        (sends as usize)
            .min(limit.saturating_sub(self.open))
            .saturating_sub(self.waiting.len())
    }
}

impl Pacing {
    /// See [`History::spare`]. `limit` is [`open_limit`] now.
    pub(super) fn spare(&self, limit: usize) -> usize {
        lock(&self.0.history).spare(limit, Instant::now())
    }

    /// Waits for `ask`'s turn. `urgency` is asked again meanwhile: a study can come to wait for
    /// what the backfill of a chart asked first. `go_on` ends the wait with its error.
    pub(super) fn wait(
        &self,
        ask: Ask<'_>,
        urgency: impl Fn() -> Urgency,
        go_on: impl Fn() -> Result<(), Error>,
    ) -> Result<Slot, Error> {
        #[cfg(test)]
        if lock(&self.0.history).unpaced {
            return Ok(self.unpaced());
        }
        #[cfg(test)]
        let queued = Instant::now();
        let id = lock(&self.0.history).join(ask, urgency(), Instant::now());
        let place = Place(self, id);
        loop {
            go_on()?;
            let mut history = lock(&self.0.history);
            let now_urgent = urgency();
            if let Some(waiting) = history.waiting.iter_mut().find(|w| w.id == id) {
                waiting.urgency = now_urgent;
            }
            match history.turn(id, ask.limit, Instant::now()) {
                Ok(()) => break,
                // Short enough to notice a pause or a more urgent reader.
                Err(wait) => drop(
                    self.0
                        .changed
                        .wait_timeout(history, wait.min(Duration::from_millis(100)))
                        .unwrap_or_else(PoisonError::into_inner),
                ),
            }
        }
        drop(place);
        #[cfg(test)]
        if std::env::var_os("LOCAL_CHARTS_TRACE_PACING").is_some() {
            eprintln!(
                "held {:.0?} {} {}",
                queued.elapsed(),
                ask.ticker,
                ask.length.label()
            );
        }
        Ok(Slot(self.clone()))
    }

    /// Slows down after a pacing refusal and says until when nothing may be asked.
    pub(super) fn refused(&self) -> Instant {
        let until = lock(&self.0.history).refused(Instant::now());
        self.0.changed.notify_all();
        until
    }

    /// The same after the program said that it is sent too many messages.
    pub(super) fn overloaded(&self) -> Instant {
        let until = lock(&self.0.history).overloaded(Instant::now());
        self.0.changed.notify_all();
        until
    }

    /// A slot out of turn. Every later request goes at once too: for tests of what is answered.
    #[cfg(test)]
    pub(super) fn unpaced(&self) -> Slot {
        let mut history = lock(&self.0.history);
        history.unpaced = true;
        history.open += 1;
        drop(history);
        Slot(self.clone())
    }

    pub(super) fn answered(&self) {
        lock(&self.0.history).answered();
    }

    pub(super) fn unanswered(&self, ticker: &str) {
        lock(&self.0.history).unanswered(ticker, Instant::now());
    }
}

/// Where the time of a live measurement went, printed when `LOCAL_CHARTS_TRACE_PACING` is set.
#[cfg(test)]
pub(super) fn trace(
    what: &str,
    request: &local_charts_market::ports::gateway::BarsRequest<'_>,
    took: Duration,
) {
    if std::env::var_os("LOCAL_CHARTS_TRACE_PACING").is_some() {
        eprintln!(
            "{what} {took:.0?} {} {} {:?} x{} older={}",
            request.ticker,
            request.length.label(),
            request.feed,
            request.count,
            request.before_ms.is_some()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OPEN: usize = 46;
    const DAILY: Timeframe = Timeframe::DAY_1;
    const MS: Duration = Duration::from_millis(1);

    fn ask(ticker: &str, length: Timeframe, end: Option<i64>) -> Ask<'_> {
        Ask {
            ticker,
            length,
            end,
            limit: OPEN,
        }
    }

    impl History {
        /// One request with nobody else in the queue, answered at once.
        fn admit(
            &mut self,
            ticker: &str,
            length: Timeframe,
            end: Option<i64>,
            now: Instant,
        ) -> Result<(), Duration> {
            let id = self.join(ask(ticker, length, end), Urgency::Shown, now);
            let turn = self.turn(id, OPEN, now);
            self.leave(id);
            if turn.is_ok() {
                self.open -= 1;
            }
            turn
        }

        /// The ids that go in the hour after `now`, a millisecond at a time, each answered at
        /// once, with the time they went.
        fn drain(&mut self, now: Instant) -> Vec<(u64, Duration)> {
            let mut went = Vec::new();
            let mut at = now;
            while !self.waiting.is_empty() && at < now + Duration::from_secs(3_600) {
                let ids: Vec<u64> = self.waiting.iter().map(|waiting| waiting.id).collect();
                for id in ids {
                    if self.turn(id, OPEN, at).is_ok() {
                        self.open -= 1;
                        went.push((id, at - now));
                    }
                }
                at += MS;
            }
            went
        }
    }

    #[test]
    fn a_layout_shares_one_bounded_burst_and_then_keeps_to_the_rate() {
        let mut pace = History::default();
        let start = Instant::now();
        for n in 0..BURST {
            assert_eq!(pace.spare(OPEN, start), (BURST - n) as usize);
            pace.admit(&n.to_string(), DAILY, None, start).unwrap();
        }
        assert_eq!(pace.spare(OPEN, start), 0);
        assert_eq!(pace.spare(OPEN, start + SPACING), 1);
        assert_eq!(pace.admit("more", DAILY, None, start), Err(SPACING));
        for n in 1..=50 {
            let now = start + n * SPACING;
            let key = format!("next{n}");
            assert!(pace.admit(&key, DAILY, None, now - MS).is_err());
            pace.admit(&key, DAILY, None, now).unwrap();
        }
        let idle = start + Duration::from_secs(120);
        for n in 0..BURST {
            pace.admit(&n.to_string(), DAILY, None, idle).unwrap();
        }
        assert!(pace.admit("more", DAILY, None, idle).is_err());
        assert_eq!(pace.recent.len(), BURST as usize);
    }

    /// What the phone link asks before it sends a request of its own.
    #[test]
    fn room_for_a_phone_counts_what_is_open_what_waits_and_a_slow_rate() {
        let mut pace = History::default();
        let start = Instant::now();
        let whole = BURST as usize;
        pace.open = OPEN - 3;
        assert_eq!(pace.spare(OPEN, start), 3);
        let id = pace.join(ask("AAPL", DAILY, None), Urgency::Shown, start);
        assert_eq!(pace.spare(OPEN, start), 2);
        pace.leave(id);
        pace.open = 0;

        let until = pace.refused(start);
        assert_eq!(pace.spare(OPEN, start), whole, "refused, not kept waiting");
        // Slow, but not shut: one at a time, and never behind another.
        assert_eq!(pace.spare(OPEN, until), whole);
        let id = pace.join(ask("AAPL", DAILY, None), Urgency::Older, until);
        assert_eq!(pace.spare(OPEN, until), 0);
        pace.leave(id);
        pace.admit("AAPL", DAILY, None, until).unwrap();
        assert_eq!(pace.spare(OPEN, until), 0);
        assert_eq!(pace.spare(OPEN, until + SLOW_SPACING), whole);
    }

    #[test]
    fn no_second_ever_holds_half_of_the_messages_the_program_takes() {
        let mut pace = History::default();
        let start = Instant::now();
        for n in 0..200 {
            let urgency = [Urgency::Shown, Urgency::Study, Urgency::Older][n % 3];
            pace.join(ask(&n.to_string(), DAILY, None), urgency, start);
        }
        let went = pace.drain(start);
        assert_eq!(went.len(), 200);
        for (index, (_, at)) in went.iter().enumerate() {
            let second = went[index..]
                .iter()
                .take_while(|(_, other)| *other - *at < Duration::from_secs(1))
                .count();
            assert!(second <= 22, "{second} requests in one second");
        }
    }

    #[test]
    fn paging_back_leaves_room_for_siblings_and_repeating_the_page_still_waits() {
        let mut pace = History::default();
        let start = Instant::now();
        pace.admit("AAPL", DAILY, None, start).unwrap();
        assert_eq!(
            pace.admit("AAPL", DAILY, Some(11), start),
            Err(PAGE_SPACING)
        );
        let next = start + PAGE_SPACING;
        pace.admit("AAPL", DAILY, Some(11), next).unwrap();
        assert_eq!(
            pace.admit("AAPL", DAILY, Some(11), next),
            Err(REPEAT_SPACING)
        );
        pace.admit("AAPL", DAILY, Some(10), next + PAGE_SPACING)
            .unwrap();
    }

    #[test]
    fn repeated_requests_wait_but_another_interval_or_symbol_can_pass() {
        let mut pace = History::default();
        let start = Instant::now();
        pace.admit("AAPL", DAILY, None, start).unwrap();
        assert_eq!(pace.admit("AAPL", DAILY, None, start), Err(REPEAT_SPACING));
        for tf in [
            Timeframe::MINUTE_1,
            Timeframe::MINUTE_5,
            Timeframe::MINUTE_15,
            Timeframe::MINUTE_30,
        ] {
            pace.admit("AAPL", tf, None, start).unwrap();
        }
        for n in 1..=3 {
            pace.admit("AAPL", DAILY, Some(n), start + PAGE_SPACING * n as u32)
                .unwrap();
        }
        pace.admit("MSFT", DAILY, None, start + REPEAT_SPACING)
            .unwrap();
        assert_eq!(
            pace.admit("AAPL", DAILY, None, start + REPEAT_SPACING),
            Err(CONTRACT_WINDOW - REPEAT_SPACING)
        );
        pace.admit("AAPL", DAILY, None, start + CONTRACT_WINDOW)
            .unwrap();
    }

    #[test]
    fn deep_backfills_cannot_burst_past_one_interval_budget() {
        let mut pace = History::default();
        let start = Instant::now();
        for n in 0..INTERVAL_MAX {
            let at = start + PAGE_SPACING * n as u32;
            pace.admit("SPY", DAILY, Some(100 - n as i64), at).unwrap();
        }
        let elapsed = PAGE_SPACING * INTERVAL_MAX as u32;
        assert_eq!(
            pace.admit("SPY", DAILY, Some(55), start + elapsed),
            Err(CONTRACT_WINDOW - elapsed)
        );
        pace.admit("SPY", DAILY, Some(55), start + CONTRACT_WINDOW)
            .unwrap();
    }

    #[test]
    fn charts_go_first_then_their_studies_then_older_bars_and_nothing_starves() {
        let mut pace = History::default();
        let start = Instant::now();
        let order = [
            Urgency::Background,
            Urgency::Older,
            Urgency::Study,
            Urgency::Shown,
        ];
        let ids: Vec<Vec<u64>> = order
            .iter()
            .map(|urgency| {
                (0..8)
                    .map(|n| {
                        let ticker = format!("{urgency:?}{n}");
                        pace.join(ask(&ticker, DAILY, None), *urgency, start)
                    })
                    .collect()
            })
            .collect();
        let went: Vec<u64> = pace.drain(start).into_iter().map(|(id, _)| id).collect();
        let expected: Vec<u64> = ids.into_iter().rev().flatten().collect();
        assert_eq!(went, expected);

        // A page behind an endless line of charts goes all the same.
        let mut pace = History::default();
        let page = pace.join(ask("old", DAILY, Some(1)), Urgency::Background, start);
        let mut at = start;
        let mut n = 0;
        while pace.waiting.iter().any(|waiting| waiting.id == page) {
            pace.join(ask(&n.to_string(), DAILY, None), Urgency::Shown, at);
            n += 1;
            let ids: Vec<u64> = pace.waiting.iter().map(|waiting| waiting.id).collect();
            for id in ids {
                if pace.turn(id, OPEN, at).is_ok() {
                    pace.open -= 1;
                }
            }
            at += SPACING / 2;
            assert!(at - start < Duration::from_secs(60), "the page starved");
        }
    }

    #[test]
    fn open_requests_stay_under_the_cap_and_the_last_ones_are_kept_for_charts() {
        assert_eq!((open_limit(0), kept_limit(0)), (OPEN, 40));
        assert_eq!((open_limit(20), kept_limit(20)), (36, 30));
        assert_eq!((open_limit(50), kept_limit(50)), (21, 15));
        assert_eq!((open_limit(500), kept_limit(500)), (16, 10));
        assert_eq!([0, 50, 200].map(line_limit), [40, 15, 10]);
        let mut pace = History::default();
        let mut at = Instant::now();
        let mut turn = |pace: &mut History, urgency| {
            at += Duration::from_secs(5);
            let id = pace.join(ask("X", DAILY, None), urgency, at);
            let turn = pace.turn(id, OPEN, at);
            pace.leave(id);
            turn.is_ok()
        };
        for _ in 0..OPEN - OPEN_RESERVED {
            assert!(turn(&mut pace, Urgency::Study));
        }
        assert!(!turn(&mut pace, Urgency::Study));
        for _ in 0..OPEN_RESERVED {
            assert!(turn(&mut pace, Urgency::Shown));
        }
        assert!(!turn(&mut pace, Urgency::Shown));
        pace.open -= 1;
        assert!(turn(&mut pace, Urgency::Shown));
        // Every stream that is kept leaves room for the least urgent page.
        pace.open = kept_limit(0);
        assert!(turn(&mut pace, Urgency::Background));
    }

    #[test]
    fn waiting_long_moves_a_page_up_but_not_into_what_is_kept_for_charts() {
        let mut pace = History::default();
        let start = Instant::now();
        pace.open = OPEN - OPEN_RESERVED;
        let page = pace.join(ask("OLD", DAILY, Some(1)), Urgency::Older, start);
        let later = start + Duration::from_secs(40);
        assert!(pace.turn(page, OPEN, later).is_err());
        // The page stays first in line, but the chart does not wait for it.
        let chart = pace.join(ask("NEW", DAILY, None), Urgency::Shown, later);
        assert!(pace.turn(page, OPEN, later).is_err());
        pace.turn(chart, OPEN, later).unwrap();
        // With room for it, it goes before a chart that came after it.
        pace.open = 10;
        let next = pace.join(ask("NEXT", DAILY, None), Urgency::Shown, later);
        assert!(pace.turn(next, OPEN, later).is_err());
        pace.turn(page, OPEN, later).unwrap();

        // Sends of the burst are kept for charts in the same way.
        let mut pace = History::default();
        let page = pace.join(ask("OLD", DAILY, Some(1)), Urgency::Older, start);
        let later = start + Duration::from_secs(20);
        pace.refilled = Some(later + SPACING * (BURST - RESERVED));
        assert!(pace.turn(page, OPEN, later).is_err());
        let chart = pace.join(ask("NEW", DAILY, None), Urgency::Shown, later);
        pace.turn(chart, OPEN, later).unwrap();
    }

    #[test]
    fn too_many_messages_pause_for_the_whole_time_and_silence_meanwhile_shortens_nothing() {
        let start = Instant::now();
        let mut pace = History::default();
        let first = pace.refused(start);
        let late = first - MS * 100;
        assert_eq!(pace.overloaded(late), late + PAUSE);
        assert_eq!(pace.paused_until, Some(late + PAUSE));

        let mut pace = History::default();
        let mut now = start;
        for _ in 0..4 {
            now = pace.refused(now) + MS;
        }
        let until = pace.paused_until.unwrap();
        for ticker in ["A", "B", "C"] {
            pace.unanswered(ticker, until - PAUSE * 3);
        }
        pace.recover(until);
        assert_eq!(pace.spacing, SLOWEST_SPACING);
    }

    #[test]
    fn a_refusal_slows_down_at_once_and_the_rate_returns_in_steps_without_a_burst() {
        let mut pace = History::default();
        let start = Instant::now();
        let until = pace.refused(start);
        assert_eq!(until - start, PAUSE);
        // The other requests of the same moment are the same refusal.
        assert_eq!(pace.refused(start + MS * 200), until);
        let (mut at, mut went) = (until, Vec::new());
        while went.len() < 1_000 {
            match pace.admit(&went.len().to_string(), DAILY, None, at) {
                Ok(()) => went.push(at - until),
                Err(wait) => at += wait,
            }
        }
        assert!(went[1] - went[0] >= SLOW_SPACING);
        let gaps: Vec<Duration> = went.windows(2).map(|two| two[1] - two[0]).collect();
        assert!(gaps.iter().all(|gap| *gap >= SPACING), "never a burst");
        assert!(gaps.windows(2).all(|two| two[1] <= two[0] + MS));
        let whole = gaps.iter().position(|gap| *gap <= SPACING).unwrap();
        assert!(went[whole] >= STEP_AFTER * 5);

        // Refused again before it had recovered: longer and slower, up to a limit.
        let mut pace = History::default();
        let (mut now, mut pauses) = (start, Vec::new());
        for _ in 0..5 {
            let until = pace.refused(now);
            pauses.push((until - now).as_secs());
            now = until + MS;
        }
        assert_eq!(pauses, [15, 30, 60, 120, 120]);
        assert_eq!(pace.spacing, SLOWEST_SPACING);
        pace.recover(now + Duration::from_secs(3_600));
        assert_eq!((pace.spacing, pace.strikes), (SPACING, 0));
    }

    #[test]
    fn markets_that_stop_answering_together_slow_everything_but_one_silent_stock_does_not() {
        let mut pace = History::default();
        let now = Instant::now();
        for _ in 0..20 {
            pace.unanswered("NEWLISTED", now);
        }
        pace.unanswered("OTHER", now);
        pace.answered();
        pace.unanswered("THIRD", now);
        pace.unanswered("OTHER", now);
        assert_eq!(pace.spacing, SPACING);
        pace.unanswered("NEWLISTED", now);
        assert_eq!(pace.spacing, SLOW_SPACING);
        assert_eq!(pace.paused_until, None);
    }

    #[test]
    fn a_wait_ends_with_the_pause_that_interrupts_it_and_leaves_no_trace() {
        let pacing = Pacing::default();
        let paused = std::sync::atomic::AtomicBool::new(false);
        lock(&pacing.0.history).open = OPEN;
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                pacing.wait(
                    ask("AAPL", DAILY, None),
                    || Urgency::Shown,
                    || {
                        if paused.load(std::sync::atomic::Ordering::Relaxed) {
                            Err(Error::TimedOut)
                        } else {
                            Ok(())
                        }
                    },
                )
            });
            crate::service::work_queue::wait_until("it queues", || {
                !lock(&pacing.0.history).waiting.is_empty()
            });
            paused.store(true, std::sync::atomic::Ordering::Relaxed);
            pacing.refused();
            assert_eq!(waiting.join().unwrap().err(), Some(Error::TimedOut));
        });
        assert!(lock(&pacing.0.history).waiting.is_empty());
        assert_eq!(lock(&pacing.0.history).open, OPEN);
    }
}
