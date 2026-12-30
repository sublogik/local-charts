//! Immutable input from the panel host. Times are UTC milliseconds. The
//! host replaces the book when the market connection changes and retains
//! it while refreshing. No account number or raw Gateway message is needed.
use crate::model::futures::{
    Chain, Contract, History, HistoryKey, Quote, Root, Sample, valid_price,
};
use jiff::{civil::Date, tz::TimeZone};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Input supplied by the 2.0 host")
)]
pub enum Recovery {
    Reconnect,
    TakeBack,
    SignIn,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Input supplied by the 2.0 host")
)]
pub enum Reason {
    ApiReadOnly,
    AutoResubmit,
    ConfirmAccount,
    OtherSender,
    CanadianListing,
    UnknownListing,
    TradingOff,
    Restricted,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Input supplied by the 2.0 host")
)]
pub enum State {
    Loading,
    Ready,
    Asleep,
    Lost(Recovery),
    ReadOnly(Reason),
}

impl State {
    pub(super) fn connected(self) -> bool {
        matches!(self, Self::Ready | Self::ReadOnly(_) | Self::Loading)
    }
}

/// A host-assigned opaque account key within one trading session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Account {
    pub key: u64,
    pub generation: u64,
    pub paper: bool,
}

/// The decision comes from trade-core for this exact listing. A page
/// cannot infer permission from the route, ticker, currency or account.
#[derive(Clone, Debug, PartialEq)]
pub struct Permission {
    pub account: Account,
    pub listing: Arc<str>,
    pub verdict: Result<(), Reason>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Input supplied by the 2.0 host")
)]
pub enum Warning {
    NoStop,
    TooFew,
    TooMany,
    PendingCancel,
    Triggered,
    OutsideHours,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Position {
    pub account: Account,
    pub held: i64,
    pub protected: u64,
    pub warning: Option<Warning>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MarginKey {
    pub generation: u64,
    pub account: Account,
    pub con_id: i32,
    pub day: Date,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Input supplied by the 2.0 host")
)]
pub enum Margin {
    Checking,
    Unavailable,
    Reported {
        initial: f64,
        maintenance: f64,
        currency: Arc<str>,
    },
}

impl Margin {
    fn valid(&self) -> bool {
        match self {
            Self::Checking | Self::Unavailable => true,
            Self::Reported {
                initial,
                maintenance,
                currency,
            } => {
                valid_price(*initial)
                    && valid_price(*maintenance)
                    && currency.len() == 3
                    && currency.bytes().all(|c| c.is_ascii_uppercase())
            }
        }
    }
}

/// All market observations in this book are from one Gateway generation.
/// Use immutable Arcs to share a table between slots and update only the
/// fields that changed. A flat position is a timed observation too.
#[derive(Default)]
pub struct Book {
    pub generation: u64,
    pub chains: HashMap<Root, Arc<Chain>>,
    pub quotes: HashMap<i32, Arc<Sample<Quote>>>,
    pub history: HashMap<i32, Arc<History>>,
    pub positions: HashMap<i32, Sample<Position>>,
    pub permissions: HashMap<i32, Sample<Permission>>,
    pub margins: HashMap<MarginKey, Sample<Margin>>,
    pub watchlist: HashSet<i32>,
}

#[derive(Clone)]
pub struct Snapshot<'a> {
    pub revision: u64,
    pub generation: u64,
    pub now_ms: i64,
    pub confirmed_ms: Option<i64>,
    pub state: State,
    pub account: Option<Account>,
    pub zone: TimeZone,
    pub private: bool,
    /// Only the panel with keyboard focus may consume arrows.
    pub focused: bool,
    pub book: &'a Book,
}

impl Snapshot<'_> {
    pub(super) fn chain(&self, root: &Root) -> Option<&Arc<Chain>> {
        let chain = self.book.chains.get(root)?;
        (self.book.generation == self.generation
            && chain.generation == self.generation
            && chain.root == *root
            && chain.at_ms > 0
            && chain.at_ms <= self.now_ms)
            .then_some(chain)
    }

    pub(super) fn position(&self, id: i32) -> Option<Sample<Position>> {
        self.book.positions.get(&id).copied().filter(|p| {
            p.known(self.now_ms) && Some(p.value.account) == self.account && p.value.held != 0
        })
    }

    pub(super) fn permission(&self, month: &Contract) -> Result<Account, Reason> {
        let account = self.account.ok_or(Reason::ConfirmAccount)?;
        let listing = month
            .listing
            .as_ref()
            .filter(|venue| !venue.is_empty())
            .ok_or(Reason::UnknownListing)?;
        let answer = self
            .book
            .permissions
            .get(&month.con_id)
            .filter(|p| {
                p.known(self.now_ms) && p.value.account == account && p.value.listing == *listing
            })
            .ok_or(Reason::UnknownListing)?;
        answer.value.verdict.map(|()| account)
    }

    /// Only the front of the strip can ask for a one-contract preview.
    /// The host records Checking as soon as it accepts the demand. A refusal
    /// is a cached result, too. No order API is available to this page.
    pub(super) fn margin(&self, front: &Contract) -> (Option<MarginKey>, Option<Sample<Margin>>) {
        let Some(chain) = self.chain(&front.root) else {
            return (None, None);
        };
        if self.state != State::Ready
            || self.private
            || !chain.current(self.generation, self.now_ms)
            || !front.active(self.now_ms)
            || chain.front(self.now_ms).is_none_or(|m| m.as_ref() != front)
        {
            return (None, None);
        }
        let (Ok(account), Some(day)) = (self.permission(front), front.hours.date(self.now_ms))
        else {
            return (None, None);
        };
        let key = MarginKey {
            generation: self.generation,
            account,
            con_id: front.con_id,
            day,
        };
        if let Some(sample) = self
            .book
            .margins
            .get(&key)
            .filter(|m| m.known(self.now_ms) && front.hours.date(m.at_ms) == Some(day))
        {
            let value = if sample.value.valid() {
                sample.value.clone()
            } else {
                Margin::Unavailable
            };
            return (None, Some(Sample::new(value, sample.at_ms)));
        }
        (Some(key), None)
    }
}

/// The intent always carries the immutable month seen, including the conId
/// and delivery date. The host validates the revision before acting on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub generation: u64,
    pub revision: u64,
    pub month: Arc<Contract>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Link(Target),
    Continuous { series: String, resolved: Target },
    Watch { target: Target, add: bool },
    Ticket { target: Target, account: Account },
    CheckProtection { target: Target, account: Account },
    Recover(Recovery),
    SettingsChanged,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Priority {
    Rotate,
    Visible,
    Focused,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Details {
    pub root: Root,
    pub expired: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Demand {
    pub root: Root,
    pub con_id: i32,
    pub priority: Priority,
}

/// Current wishes only. The shared planner reconciles them across views,
/// grants lines and rotates overflow. No local quota or timer.
#[derive(Default, Debug)]
pub struct Wants {
    pub generation: u64,
    pub details: Vec<Details>,
    pub quotes: Vec<Demand>,
    /// Finite background reads, coalesced by trading date and contract.
    pub history: Vec<HistoryKey>,
    pub(super) trends: bool,
    pub margin: Option<MarginKey>,
}

impl Wants {
    pub(super) fn clear(&mut self, generation: u64) {
        self.generation = generation;
        self.details.clear();
        self.quotes.clear();
        self.history.clear();
        self.trends = false;
        self.margin = None;
    }

    pub(super) fn details(&mut self, root: &Root, expired: bool) {
        if let Some(want) = self.details.iter_mut().find(|d| d.root == *root) {
            want.expired |= expired;
        } else {
            self.details.push(Details {
                root: root.clone(),
                expired,
            });
        }
    }

    pub(super) fn quote(&mut self, month: &Contract, priority: Priority) {
        if let Some(want) = self.quotes.iter_mut().find(|d| d.con_id == month.con_id) {
            want.priority = want.priority.max(priority);
        } else {
            self.quotes.push(Demand {
                root: month.root.clone(),
                con_id: month.con_id,
                priority,
            });
        }
    }
}
