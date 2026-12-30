//! Only the delivery index survives a scroll. Each visible row borrows
//! data from the current book or keeps a few immutable fields for waking.
use super::data::*;
use super::navigation::{Mode, Navigation, Selection};
use crate::model::futures::{Chain, Contract, History, HistoryKey, Quote, Root, Sample, Spread};
use jiff::civil::Date;
use std::sync::{Arc, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Role {
    Continuous,
    Front,
    Next,
    Month,
    Spread,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Leg {
    pub month: Arc<Contract>,
    pub shared_delivery: bool,
    pub quote: Option<Arc<Sample<Quote>>>,
    pub history: Option<Arc<History>>,
    pub position: Option<Sample<Position>>,
    pub watched: bool,
    pub access: Result<Account, Reason>,
    pub current: bool,
    pub generation: u64,
    pub at_ms: i64,
}

impl Leg {
    fn read(s: &Snapshot<'_>, chain: &Chain, month: &Arc<Contract>) -> Self {
        let id = month.con_id;
        let first = chain
            .months()
            .partition_point(|m| m.delivery < month.delivery);
        Self {
            shared_delivery: chain
                .months()
                .get(first + 1)
                .is_some_and(|m| m.delivery == month.delivery),
            month: month.clone(),
            quote: s
                .book
                .quotes
                .get(&id)
                .filter(|q| q.known(s.now_ms) && !month.expired(s.now_ms))
                .cloned(),
            history: s
                .book
                .history
                .get(&id)
                .filter(|h| {
                    h.at_ms > 0
                        && h.at_ms <= s.now_ms
                        && HistoryKey::for_month(month, chain.generation, s.now_ms) == Some(h.key)
                })
                .cloned(),
            position: s.position(id),
            watched: s.book.watchlist.contains(&id),
            access: s.permission(month),
            generation: chain.generation,
            current: chain.current(s.generation, s.now_ms),
            at_ms: chain.at_ms,
        }
    }

    pub fn prices(&self) -> Option<&Quote> {
        self.quote.as_ref().map(|q| &q.value)
    }
}

/// The same short symbol can be in a custom list several times. Use
/// the shortest part of its identity that distinguishes all its rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Qualifier {
    None,
    Venue,
    Currency,
    Both,
}

impl Qualifier {
    fn for_root(root: &Root, roots: &[Root]) -> Self {
        let mut venue = false;
        let mut currency = false;
        for other in roots.iter().filter(|r| r.symbol() == root.symbol()) {
            venue |= root.exchange() != other.exchange();
            currency |= root.currency() != other.currency();
        }
        match (venue, currency) {
            (false, false) => Self::None,
            (true, false) => Self::Venue,
            (false, true) => Self::Currency,
            (true, true) => Self::Both,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub qualifier: Qualifier,
    pub root: Root,
    pub role: Role,
    pub near: Option<Leg>,
    pub far: Option<Leg>,
    pub priority: Priority,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intent {
    Select,
    Watch,
    Trade,
    Check,
}

impl Row {
    pub fn key(&self) -> Option<Selection> {
        let near = self.near.as_ref()?.month.con_id;
        Some(match self.role {
            Role::Continuous => Selection::Continuous,
            Role::Spread => Selection::Spread(near, self.far.as_ref()?.month.con_id),
            _ => Selection::Month(near),
        })
    }

    pub fn spread(&self, now: i64) -> Option<Spread> {
        let a = self.near.as_ref()?;
        let b = self.far.as_ref()?;
        if !a.current || !b.current {
            return None;
        }
        Spread::between((&a.month, a.prices()?), (&b.month, b.prices()?), now)
    }

    pub fn want(&self, wants: &mut Wants, nav: &Navigation, s: &Snapshot<'_>) {
        if !s.state.connected() {
            return;
        }
        let settings = &nav.settings;
        wants.details(
            &self.root,
            settings.expired && settings.mode == Mode::Months,
        );
        let focused = s.focused && nav.selection.is_some() && self.key() == nav.selection;
        for leg in self.near.iter().chain(self.far.iter()) {
            // No speculative history for invisible sparklines. An expired
            // contract has no live quote, even when its close is recent.
            let sparse = wants.trends
                && leg
                    .prices()
                    .is_none_or(|q| q.trend.through(s.now_ms).len() < 2);
            if leg.current
                && !s.private
                && self.role != Role::Spread
                && (sparse || leg.month.expired(s.now_ms))
                && leg.history.is_none()
                && let Some(key) = HistoryKey::for_month(&leg.month, s.generation, s.now_ms)
                && !wants.history.contains(&key)
            {
                wants.history.push(key);
            }
            if leg.current && leg.month.active(s.now_ms) {
                let priority = if focused {
                    Priority::Focused
                } else if self.role == Role::Spread
                    && self
                        .near
                        .as_ref()
                        .is_some_and(|n| n.month.con_id == leg.month.con_id)
                {
                    Priority::Visible
                } else {
                    self.priority
                };
                wants.quote(&leg.month, priority);
            }
        }
    }

    /// Re-check the exact row at the interaction boundary. Never retarget
    /// a click to a new front or a newly sorted row.
    pub fn action(&self, intent: Intent, s: &Snapshot<'_>) -> Option<Action> {
        if !matches!(s.state, State::Ready | State::ReadOnly(_)) || self.role == Role::Spread {
            return None;
        }
        let leg = self.near.as_ref()?;
        let month = &leg.month;
        let chain = s.chain(&self.root)?;
        if !chain.current(s.generation, s.now_ms)
            || chain.generation != leg.generation
            || chain.at_ms != leg.at_ms
            || !chain.months().iter().any(|m| m == month)
        {
            return None;
        }
        let target = Target {
            generation: s.generation,
            revision: s.revision,
            month: month.clone(),
        };
        if self.role == Role::Continuous {
            if intent != Intent::Select || chain.front(s.now_ms)? != month {
                return None;
            }
            return Some(Action::Continuous {
                series: chain.continuous_symbol(s.now_ms)?,
                resolved: target,
            });
        }
        match intent {
            Intent::Check => {
                let p = s.position(month.con_id)?;
                (leg.position == Some(p)).then_some(Action::CheckProtection {
                    target,
                    account: p.value.account,
                })
            }
            Intent::Select => Some(Action::Link(target)),
            Intent::Watch
                if !month.expired(s.now_ms)
                    && s.book.watchlist.contains(&month.con_id) == leg.watched =>
            {
                Some(Action::Watch {
                    target,
                    add: !leg.watched,
                })
            }
            Intent::Trade if s.state == State::Ready && month.active(s.now_ms) => {
                let account = s.permission(month).ok()?;
                (leg.access == Ok(account)).then_some(Action::Ticket { target, account })
            }
            _ => None,
        }
    }
}

/// The inspector is tied to the delivery that was on screen at open.
/// A roll or an expired filter must never silently substitute another row.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Inspection {
    Missing,
    Month(Root, i32),
    Continuous(Root, i32),
    Spread(Root, i32, i32),
}

impl Inspection {
    pub fn of(row: &Row) -> Self {
        let Some(a) = &row.near else {
            return Self::Missing;
        };
        let id = a.month.con_id;
        match row.role {
            Role::Continuous => Self::Continuous(row.root.clone(), id),
            Role::Spread => row.far.as_ref().map_or(Self::Missing, |b| {
                Self::Spread(row.root.clone(), id, b.month.con_id)
            }),
            _ => Self::Month(row.root.clone(), id),
        }
    }

    pub fn read(&self, nav: &Navigation, s: &Snapshot<'_>) -> Option<Row> {
        let (root, id, role) = match self {
            Self::Missing => return None,
            Self::Month(root, id) => (root, *id, Role::Month),
            Self::Continuous(root, id) => (root, *id, Role::Continuous),
            Self::Spread(root, id, _) => (root, *id, Role::Spread),
        };
        let c = s.chain(root)?;
        let find = |id| c.months().iter().find(|m| m.con_id == id);
        let near = if role == Role::Month {
            find(id).filter(|m| {
                !m.expired(s.now_ms) || (nav.settings.expired && m.eligible_history(s.now_ms))
            })?
        } else {
            c.front(s.now_ms).filter(|m| m.con_id == id)?
        };
        let far = if let Self::Spread(_, _, b) = self {
            let month = find(*b).filter(|m| near.can_spread_with(m, s.now_ms))?;
            Some(Leg::read(s, c, month))
        } else {
            None
        };
        Some(Row {
            qualifier: Qualifier::for_root(root, &nav.roots),
            root: root.clone(),
            near: Some(Leg::read(s, c, near)),
            far,
            role,
            priority: Priority::Visible,
        })
    }
}

/// Small index into the immutable chain. Rebuilt on a new answer, not a
/// quote update. It has no strong reference keeping an old chain alive.
#[derive(Default)]
pub(super) struct Rows {
    chain: Weak<Chain>,
    filter: Option<(Mode, bool, Option<Date>)>,
    next_cutoff: Option<i64>,
    last_ms: i64,
    next: Option<usize>,
    pub indices: Vec<usize>,
    pub shared_delivery: bool,
    front: Option<usize>,
}

impl Rows {
    pub fn update(&mut self, nav: &Navigation, s: &Snapshot<'_>) {
        let settings = &nav.settings;
        let Some(chain) = s
            .chain(&settings.root)
            .filter(|_| settings.mode != Mode::Overview)
        else {
            self.chain = Weak::new();
            self.indices.clear();
            self.shared_delivery = false;
            self.front = None;
            self.next = None;
            return;
        };
        let forward = s.now_ms >= self.last_ms;
        self.last_ms = s.now_ms;
        let day = chain.months().iter().find_map(|m| m.hours.date(s.now_ms));
        let filter = (settings.mode, settings.expired, day);
        if forward
            && self.chain.as_ptr() == Arc::as_ptr(chain)
            && self.filter == Some(filter)
            && self.next_cutoff.is_none_or(|t| t > s.now_ms)
        {
            return;
        }
        self.chain = Arc::downgrade(chain);
        self.filter = Some(filter);
        let front = chain.front(s.now_ms);
        self.next = chain
            .next(s.now_ms)
            .and_then(|n| chain.months().iter().position(|m| m.con_id == n.con_id));
        self.front = front.and_then(|f| chain.months().iter().position(|m| m.con_id == f.con_id));
        self.indices.clear();
        self.next_cutoff = None;
        self.shared_delivery = chain
            .months()
            .windows(2)
            .any(|p| p[0].delivery == p[1].delivery);
        for (index, month) in chain.months().iter().enumerate() {
            if let Some(stop) = month.stops_ms.filter(|&t| t > s.now_ms) {
                self.next_cutoff = Some(self.next_cutoff.map_or(stop, |old| old.min(stop)));
            }
            let include = match settings.mode {
                Mode::Overview => false,
                Mode::Months => {
                    !month.expired(s.now_ms)
                        || (settings.expired && month.eligible_history(s.now_ms))
                }
                Mode::Spreads => front.is_some_and(|m| m.can_spread_with(month, s.now_ms)),
            };
            if include {
                self.indices.push(index);
            }
        }
    }

    pub fn len(&self, nav: &Navigation) -> usize {
        if nav.settings.mode == Mode::Overview {
            2 * nav.roots.len()
        } else {
            self.indices.len()
        }
    }

    pub fn pinned(&self, nav: &Navigation, s: &Snapshot<'_>) -> Option<Row> {
        let root = &nav.settings.root;
        if nav.settings.mode != Mode::Months {
            return None;
        }
        let chain = s.chain(root)?;
        let front = chain.front(s.now_ms)?;
        Some(Row {
            qualifier: Qualifier::None,
            root: root.clone(),
            role: Role::Continuous,
            near: Some(Leg::read(s, chain, front)),
            far: None,
            priority: Priority::Visible,
        })
    }

    pub fn get(&self, n: usize, nav: &Navigation, s: &Snapshot<'_>) -> Option<Row> {
        let settings = &nav.settings;
        if settings.mode == Mode::Overview {
            let root = nav.roots.get(n / 2)?;
            let front = n.is_multiple_of(2);
            let near = s.chain(root).and_then(|c| {
                let m = if front {
                    c.front(s.now_ms)
                } else {
                    c.next(s.now_ms)
                }?;
                Some(Leg::read(s, c, m))
            });
            return Some(Row {
                qualifier: Qualifier::for_root(root, &nav.roots),
                root: root.clone(),
                role: if front { Role::Front } else { Role::Next },
                near,
                far: None,
                priority: Priority::Visible,
            });
        }
        let pos = if settings.descending {
            self.indices.len().checked_sub(n.checked_add(1)?)?
        } else {
            n
        };
        let index = *self.indices.get(pos)?;
        let chain = s.chain(&settings.root)?;
        let month = chain.months().get(index)?;
        let priority = if self.front.is_some_and(|i| (i..i + 4).contains(&index)) {
            Priority::Visible
        } else {
            Priority::Rotate
        };
        let spread = settings.mode == Mode::Spreads;
        let (role, near, far) = if spread {
            (
                Role::Spread,
                chain.front(s.now_ms)?,
                Some(Leg::read(s, chain, month)),
            )
        } else {
            let role = if self.front == Some(index) {
                Role::Front
            } else if self.next == Some(index) {
                Role::Next
            } else {
                Role::Month
            };
            (role, month, None)
        };
        Some(Row {
            qualifier: Qualifier::None,
            root: settings.root.clone(),
            role,
            near: Some(Leg::read(s, chain, near)),
            far,
            priority,
        })
    }

    pub fn inspect(&self, nav: &Navigation, s: &Snapshot<'_>) -> Inspection {
        if nav.selection == Some(Selection::Continuous) {
            return self
                .pinned(nav, s)
                .as_ref()
                .map_or(Inspection::Missing, Inspection::of);
        }
        if nav.selection.is_none()
            && nav.settings.mode == Mode::Months
            && let Some(front) = s.chain(&nav.settings.root).and_then(|c| c.front(s.now_ms))
        {
            return Inspection::Month(nav.settings.root.clone(), front.con_id);
        }
        let n = if nav.selection.is_none() {
            Some(0)
        } else {
            self.locate(nav, s)
        };
        n.and_then(|n| self.get(n, nav, s))
            .as_ref()
            .map_or(Inspection::Missing, Inspection::of)
    }

    pub fn locate(&self, nav: &Navigation, s: &Snapshot<'_>) -> Option<usize> {
        let selection = nav.selection?;
        if nav.settings.mode == Mode::Overview {
            return (0..self.len(nav))
                .find(|&n| self.get(n, nav, s).and_then(|r| r.key()) == Some(selection));
        }
        let chain = s.chain(&nav.settings.root)?;
        let id = match selection {
            Selection::Month(id) if nav.settings.mode == Mode::Months => id,
            Selection::Continuous if nav.settings.mode == Mode::Months => {
                chain.front(s.now_ms)?.con_id
            }
            Selection::Spread(near, id)
                if nav.settings.mode == Mode::Spreads && chain.front(s.now_ms)?.con_id == near =>
            {
                id
            }
            _ => return None,
        };
        let pos = self
            .indices
            .iter()
            .position(|i| chain.months()[*i].con_id == id)?;
        Some(if nav.settings.descending {
            self.indices.len() - 1 - pos
        } else {
            pos
        })
    }
}
