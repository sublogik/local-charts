use super::super::recovery::{ASK_TAKEN_AGAIN, COMPETING_SESSION};
use super::*;
use std::collections::HashMap;

const TURN_MS: i64 = 5000;
const REFRESH_OI_MS: i64 = 300_000;
const RETRY_PERMISSION_MS: i64 = 60_000;

// One conid can be requested through SMART and directly at the same time.
// Share only truly identical lines. The books on two venues can differ.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    id: i32,
    exchange: Arc<str>,
}

impl Key {
    fn of(c: &Contract) -> Self {
        Self {
            id: c.id,
            exchange: c.expiry.series.exchange.clone(),
        }
    }
    fn matches(&self, c: &Contract) -> bool {
        self.id == c.id && self.exchange == c.expiry.series.exchange
    }
}

struct Line<T> {
    stream: T,
    opened_ms: i64,
    drained_ms: i64,
}

struct Refusal {
    contract: Arc<Contract>,
    error: Error,
    at_ms: i64,
}

fn for_one_contract(error: &Error) -> bool {
    // No such listing, no subscription, or no delayed data. A pace or line
    // refusal applies to the connection and must reach the global planner.
    matches!(
        error,
        Error::Refused {
            code: 200 | 354 | 10089 | 10168,
            ..
        }
    )
}

pub(super) fn free_lines(reserved: usize, active: usize, own: usize) -> usize {
    100usize
        .saturating_sub(reserved)
        .saturating_sub(active.saturating_sub(own))
}

/// A worker-owned set of granted streams. The panel never opens one. The host
/// combines visible views, deducts other uses and the account reserve, and
/// passes the grant here. Priorities and limits across panels belong to it.
pub struct Pool<S: Source> {
    pub source: S,
    open: HashMap<Key, Line<S::Stream>>,
    quotes: HashMap<Key, Quote>,
    refusals: HashMap<Key, Refusal>,
    requested: Vec<Arc<Contract>>,
    requested_focus: usize,
    order: Vec<Arc<Contract>>,
    pinned: usize,
    turn_ms: i64,
    grant: usize,
    generation: u64,
    connection: u64,
    competing: Option<(i64, Error)>,
    last_ms: i64,
    replan: bool,
}

impl<S: Source> Pool<S> {
    pub fn new(source: S) -> Self {
        Self {
            connection: source.connection(),
            competing: None,
            source,
            open: HashMap::new(),
            quotes: HashMap::new(),
            refusals: HashMap::new(),
            requested: Vec::new(),
            requested_focus: 0,
            order: Vec::new(),
            pinned: 0,
            turn_ms: 0,
            grant: 0,
            generation: 0,
            last_ms: 0,
            replan: true,
        }
    }

    pub fn quotes(&self) -> impl ExactSizeIterator<Item = &Quote> {
        self.quotes.values()
    }

    pub fn quote(&self, contract: &Contract) -> Option<&Quote> {
        self.quotes
            .get(&Key::of(contract))
            .filter(|q| q.contract.as_ref() == contract)
    }

    /// The host publishes a book for one panel. Its legs and table share a
    /// series, so conid alone is unambiguous again inside this snapshot.
    pub fn copy_quotes(&self, demand: &Demand, s: &mut Snapshot) {
        s.quotes.clear();
        if self.generation != s.generation || demand.underlying.as_ref() != Some(&s.underlying) {
            return;
        }
        let Some(expiry) = &demand.expiry else {
            return;
        };
        if expiry.series.underlying != s.underlying {
            return;
        }
        for c in &demand.quotes {
            if c.expiry.series == expiry.series
                && let Some(q) = self.quote(c)
            {
                s.quotes.insert(c.id, q.clone());
            }
        }
    }

    /// Fallback if the shared underlying line has no usable spot. Read only
    /// this underlying's active model ticks. Never open a line for a label.
    pub fn model_spot(&self, underlying: &Underlying) -> Option<(Figure, Feed)> {
        self.quotes
            .values()
            .filter(|q| q.active && q.contract.expiry.series.underlying.as_ref() == underlying)
            .filter_map(|q| Some((q.model_spot?, q.feed, q.contract.id)))
            .max_by_key(|(price, feed, id)| (price.at_ms, *feed == Feed::Live, *id))
            .map(|(price, feed, _)| (price, feed))
    }

    /// The host can show the account's actual permission failure. Only it
    /// knows whether the missing subscription for this listing is OPRA.
    pub fn refusal(&self, c: &Contract) -> Option<&Error> {
        self.refusals
            .get(&Key::of(c))
            .filter(|r| r.contract.as_ref() == c)
            .map(|r| &r.error)
    }

    fn reset(&mut self) {
        self.open.clear();
        self.quotes.clear();
        self.refusals.clear();
        self.order.clear();
        self.replan = true;
    }

    /// Merge all visible panels first, with the `focused` legs at the front.
    /// An empty slice immediately relinquishes all lines, including these legs.
    pub fn refresh(
        &mut self,
        visible: &[Arc<Contract>],
        focused: usize,
        granted: usize,
        generation: u64,
        now_ms: i64,
    ) -> Result<Lines, Error> {
        let connection = self.source.connection();
        let replaced = self.connection != connection || now_ms < self.last_ms;
        if replaced {
            self.competing = None;
        }
        if self.generation != generation || replaced {
            self.reset();
            self.connection = connection;
            self.generation = generation;
        }
        self.last_ms = now_ms;
        // A 10197 applies to the whole connection, even if another tab
        // replaces the demand or a terminated stream resets the pool.
        if let Some((until, error)) = &self.competing {
            if now_ms >= *until {
                self.competing = None;
            } else if !visible.is_empty() && granted > 0 {
                return Err(error.clone());
            }
        }
        let result = self.update(visible, focused.min(visible.len()), granted, now_ms);
        if let Err(
            error @ Error::Refused {
                code: COMPETING_SESSION,
                ..
            },
        ) = &result
        {
            self.competing = Some((
                now_ms.saturating_add(ASK_TAKEN_AGAIN.as_millis() as i64),
                error.clone(),
            ));
        }
        // A later read can encounter a reconnect after an earlier line
        // checked its own stamp. Never publish a batch across that gap.
        if self.connection != self.source.connection()
            || self
                .open
                .values()
                .any(|line| !self.source.current(&line.stream))
        {
            self.reset();
            // Keep the actual refusal when it also ended the subscription.
            return Err(result.err().unwrap_or(Error::ConnectionLost));
        }
        if result.is_err() {
            self.open.clear();
            for q in self.quotes.values_mut() {
                q.active = false;
            }
        }
        result
    }

    fn plan(
        &mut self,
        visible: &[Arc<Contract>],
        focused: usize,
        grant: usize,
        now_ms: i64,
    ) -> Result<(), Error> {
        // Reuse the old plan between changes, even with overlapping panels.
        if !self.replan
            && self.grant == grant
            && self.requested_focus == focused
            && self.requested == visible
            && self
                .refusals
                .values()
                .all(|r| now_ms.saturating_sub(r.at_ms) < RETRY_PERMISSION_MS)
        {
            return Ok(());
        }
        let mut by_key = HashMap::with_capacity(visible.len());
        let mut order = Vec::with_capacity(visible.len());
        let mut priority = 0;
        for (i, c) in visible.iter().enumerate() {
            let k = Key::of(c);
            if let Some(known) = by_key.insert(k.clone(), c) {
                if known != c {
                    return Err(Error::Malformed("ambiguous option route".into()));
                }
                continue;
            }
            if self.refusals.get(&k).is_some_and(|r| {
                &r.contract == c && now_ms.saturating_sub(r.at_ms) < RETRY_PERMISSION_MS
            }) {
                continue;
            }
            order.push(c.clone());
            priority += usize::from(i < focused);
        }
        self.refusals.retain(|id, r| {
            by_key.get(id) == Some(&&r.contract)
                && now_ms.saturating_sub(r.at_ms) < RETRY_PERMISSION_MS
        });
        self.quotes
            .retain(|id, q| by_key.get(id) == Some(&&q.contract));
        let focus_changed = self.requested_focus != focused
            || self.requested.get(..focused) != Some(&visible[..focused]);
        self.requested.clear();
        self.requested.extend_from_slice(visible);
        self.requested_focus = focused;
        self.replan = false;
        // Keep the strategy together when at least one line remains for the
        // table. With even less room everyone takes a turn.
        let pinned = if priority < grant { priority } else { 0 };
        // The ATM window can move one strike back and forth, and the grant
        // can change between turns. Keep the order of the waiting contracts
        // in both cases. Only a new focus or a new list starts at the front.
        if !focus_changed
            && self.grant > 0
            && grant > 0
            && self.order.len() > self.grant
            && order.len() > grant
        {
            // The new fixed legs come first. Formerly fixed legs rejoin at
            // the back when they have to rotate with the rest of the table.
            for c in &order[..pinned] {
                by_key.remove(&Key::of(c));
            }
            self.order.drain(..self.pinned);
            self.order.retain(|c| {
                let k = Key::of(c);
                if by_key.get(&k) != Some(&c) || self.refusals.contains_key(&k) {
                    return false;
                }
                by_key.remove(&k);
                true
            });
            if !self.order.is_empty() {
                self.order.splice(..0, order[..pinned].iter().cloned());
                self.order.extend(
                    order
                        .into_iter()
                        .filter(|c| by_key.contains_key(&Key::of(c))),
                );
                self.grant = grant;
                self.pinned = pinned;
                return Ok(());
            }
        }
        self.order = order;
        self.turn_ms = now_ms;
        self.grant = grant;
        self.pinned = pinned;
        Ok(())
    }

    fn update(
        &mut self,
        visible: &[Arc<Contract>],
        focused: usize,
        granted: usize,
        now_ms: i64,
    ) -> Result<Lines, Error> {
        let grant = granted.min(self.source.limit(self.open.len())).min(100);
        self.plan(visible, focused, grant, now_ms)?;
        let (fixed, wheel) = self.order.split_at_mut(self.pinned);
        let seats = grant - fixed.len();
        let rotating = seats > 0 && wheel.len() > seats;
        if rotating && now_ms.saturating_sub(self.turn_ms) >= TURN_MS {
            wheel.rotate_left(seats);
            self.turn_ms = now_ms;
        }
        let batch = fixed.iter().chain(wheel.iter().take(seats));
        // Free old leases before taking new ones, even on a route change.
        self.open.retain(|id, line| {
            let keep = self.quotes.contains_key(id)
                && batch.clone().any(|c| id.matches(c))
                && (0..REFRESH_OI_MS).contains(&now_ms.saturating_sub(line.opened_ms));
            if !keep && let Some(q) = self.quotes.get_mut(id) {
                q.active = false;
            }
            keep
        });
        let mut available = grant;
        for c in batch.clone() {
            let id = Key::of(c);
            let own = self.open.len();
            if let std::collections::hash_map::Entry::Vacant(slot) = self.open.entry(id.clone()) {
                // Opening a batch can take long enough for the reserve or
                // another reader's usage to change in the meantime.
                available = grant.min(self.source.limit(own));
                if available < grant {
                    break;
                }
                let stream = match self.source.open(c) {
                    Ok(stream) => stream,
                    Err(error) if for_one_contract(&error) => {
                        self.refusals.insert(
                            id,
                            Refusal {
                                contract: c.clone(),
                                error,
                                at_ms: now_ms,
                            },
                        );
                        self.replan = true;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                slot.insert(Line {
                    stream,
                    opened_ms: now_ms,
                    drained_ms: now_ms,
                });
                self.quotes
                    .insert(id.clone(), Quote::new(c.clone(), self.generation));
            }
            let line = self.open.get_mut(&id).ok_or(Error::ConnectionLost)?;
            let quote = self.quotes.get_mut(&id).ok_or(Error::ConnectionLost)?;
            // A tick has no wall-clock stamp. Use the start of its arrival
            // interval so a stalled worker cannot make old prices look fresh.
            match self.source.read(&mut line.stream, quote, line.drained_ms) {
                Ok(()) => {
                    quote.drained(line.drained_ms, now_ms);
                    line.drained_ms = now_ms;
                }
                Err(error) if for_one_contract(&error) => {
                    self.refusals.insert(
                        id.clone(),
                        Refusal {
                            contract: c.clone(),
                            error,
                            at_ms: now_ms,
                        },
                    );
                    self.replan = true;
                    quote.active = false;
                    self.open.remove(&id);
                }
                Err(error) => return Err(error),
            }
        }
        // A reservation can change during the last subscribe or while
        // draining an existing stream. Reconcile before publishing prices.
        available = available.min(self.source.limit(self.open.len()));
        if available < grant {
            self.replan = true;
            self.open.retain(|id, _| {
                let keep = batch.clone().take(available).any(|c| id.matches(c));
                if !keep && let Some(q) = self.quotes.get_mut(id) {
                    q.active = false;
                }
                keep
            });
        }
        Ok(Lines {
            open: self.open.len(),
            granted: available,
            rotating_since_ms: (available > 0 && self.order.len() > available)
                .then_some(self.turn_ms),
        })
    }
}
