//! Types at the panel boundary. All account, position and order inputs have
//! already been scoped by the accounts host to the selected account and conid.
use crate::i18n::tr;
use crate::model::book::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Page {
    BookTrader,
    Depth,
    TimeAndSales,
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Self::BookTrader => tr!("BookTrader"),
            Self::Depth => tr!("Market depth"),
            Self::TimeAndSales => tr!("Time & Sales"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State<'a> {
    Loading,
    Ready,
    Asleep,
    Lost(&'a str),
    ReadOnly(&'a str),
}

/// An opaque host key, independent of the label shown to the person.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Account {
    pub key: u64,
    pub live: bool,
}

#[derive(Clone, Copy)]
pub struct Choice<'a> {
    pub account: Account,
    pub label: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Listing {
    /// A positive decision from the trading rules, not inferred from the ticker.
    Permitted,
    Canadian,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Role {
    Limit,
    Stop,
    Target(u8),
    Protection(u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Working {
    pub permanent_id: i64,
    pub client: i32,
    pub side: Side,
    pub price: Price,
    pub remaining: f64,
    pub role: Role,
    pub at: i64,
    pub confirmed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub units: f64,
    pub average: Option<Price>,
}

/// An asynchronous reply to Earlier. Always carry the original request key,
/// even on error. None for the rows means the read failed and can be retried.
#[derive(Clone, Copy)]
pub struct ArchivePage<'a> {
    pub contract: &'a Contract,
    pub before: u64,
    pub rows: Option<&'a [Print]>,
}

/// One UI revision, including the host's time of confirmation. Reasons are
/// localized at the host, with no raw Gateway messages or account numbers.
pub struct Snapshot<'a> {
    pub market: &'a Market,
    pub grid: Option<&'a Grid>,
    pub state: State<'a>,
    pub now: i64,
    pub confirmed_at: i64,
    pub generation: u64,
    pub revision: u64,
    pub listing: Listing,
    pub account: Option<Account>,
    pub accounts: &'a [Choice<'a>],
    pub orders: &'a [Working],
    pub position: Option<Timed<Position>>,
    /// Includes unconfirmed entries which do not yet have a working order.
    pub unconfirmed: bool,
    pub warning: Option<&'a str>,
    pub private: bool,
    pub depth_used: usize,
    /// Result of an Earlier action, scoped to this contract. Newest first.
    pub earlier: Option<ArchivePage<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrderKind {
    Limit,
    Stop,
    Market,
}

/// Sufficient to reject a stale intent at the receiving end. The dispatcher
/// must still validate the plan, listing, order terms and account independently.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub contract: Contract,
    pub account: Account,
    pub generation: u64,
    pub revision: u64,
    /// One market revision includes every print and every off-screen level.
    /// Preserve the original read even if a later, unrelated tick arrives.
    pub market_revision: u64,
    pub grid: Option<Grid>,
    pub bid_size: Option<Timed<f64>>,
    pub ask_size: Option<Timed<f64>>,
    pub last_size: Option<Timed<f64>>,
    pub confirmed_at: i64,
    pub pair: Option<Pair>,
    pub last: Option<Timed<Price>>,
    pub position: Option<Timed<Position>>,
}

/// The level exactly as it was displayed at press time. A blank depth
/// cell still has a tradable grid price but carries no invented size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayedLevel {
    pub feed: DepthFeed,
    pub ticks: u32,
    pub size: Option<Timed<f64>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Intent {
    pub seen: Seen,
    pub side: Side,
    pub kind: OrderKind,
    /// For Market, the displayed opposite quote is a reference, not a limit.
    pub price: Price,
    pub quantity: u32,
    pub instant: bool,
    pub level: Option<DisplayedLevel>,
}

impl Intent {
    /// Revision advances on every market event, even an unrelated print.
    /// Compare everything that could affect the decision, including new fields.
    pub(super) fn same_decision(&self, mut release: Self) -> bool {
        release.seen.market_revision = self.seen.market_revision;
        self == &release
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Review(Intent),
    Edit {
        seen: Seen,
        order: Working,
        to: Option<Price>,
    },
    ReviewCancel {
        seen: Seen,
        orders: Vec<Working>,
    },
    FillTicket {
        contract: Contract,
        price: Price,
        at: i64,
    },
    Account(Account),
    Exchange(Arc<str>),
    MoveDepth(Contract),
    Earlier {
        contract: Contract,
        before: u64,
    },
    Reconnect,
    Check,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Block {
    State,
    Listing,
    Account,
    Stale,
    Grid,
    Pending,
    Crossed,
    Quote,
    Depth,
    Updating,
}

impl Seen {
    pub(super) fn same_entry(&self, now: Seen) -> bool {
        self == &Self {
            market_revision: self.market_revision,
            ..now
        }
    }

    /// Quotes are irrelevant to a cancel. The caller also checks the exact orders.
    pub(super) fn same_account_read(&self, now: &Seen) -> bool {
        self.account == now.account
            && self.generation == now.generation
            && self.contract == now.contract
            && self.revision == now.revision
    }
}

impl Snapshot<'_> {
    pub(super) fn market_time(&self, page: Page) -> Option<i64> {
        let m = self.market;
        if page == Page::TimeAndSales {
            return m.tape.iter().next_back().map(|p| p.trade.at);
        }
        let book = m
            .depth_at
            .filter(|_| !m.book.rows(Side::Bid).is_empty() || !m.book.rows(Side::Ask).is_empty());
        let q = &m.quotes;
        let newest = |level: &Quote| {
            level
                .price
                .map(|price| price.at.max(level.size.map_or(0, |p| p.at)))
        };
        let pair = newest(&q.bid).max(newest(&q.ask));
        if page == Page::Depth {
            book.or(pair)
        } else {
            book.max(pair).max(newest(&q.last))
        }
    }

    pub(super) fn warning_text(&self) -> Option<&str> {
        if self.pending() {
            Some(tr!("Unconfirmed order"))
        } else {
            self.warning
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.unconfirmed || self.orders.iter().any(|o| !o.confirmed)
    }

    pub(super) fn seen(&self) -> Result<Seen, Block> {
        if self.state != State::Ready {
            return Err(Block::State);
        }
        if self.listing != Listing::Permitted || !self.market.contract.valid() {
            return Err(Block::Listing);
        }
        let account = self
            .account
            .filter(|a| {
                self.accounts
                    .iter()
                    .filter(|c| c.account.key == a.key)
                    .map(|c| c.account)
                    .eq([*a])
            })
            .ok_or(Block::Account)?;
        if self.generation == 0 || self.confirmed_at <= 0 || self.confirmed_at > self.now {
            return Err(Block::Stale);
        }
        Ok(Seen {
            contract: self.market.contract.clone(),
            account,
            generation: self.generation,
            revision: self.revision,
            market_revision: self.market.revision,
            grid: self.grid.cloned(),
            bid_size: self.market.quotes.bid.size,
            ask_size: self.market.quotes.ask.size,
            last_size: self.market.quotes.last.size,
            confirmed_at: self.confirmed_at,
            pair: self.market.quotes.live_pair(self.now),
            last: self.market.quotes.last.price,
            position: self.position,
        })
    }

    pub(super) fn entry(&self) -> Result<Seen, Block> {
        let seen = self.seen()?;
        if self.position.is_some_and(|p| {
            p.at <= 0
                || p.at > self.now
                || !p.value.units.is_finite()
                || p.value.average.is_some_and(|a| !valid_price(a))
        }) {
            return Err(Block::Stale);
        }
        if self.pending() {
            return Err(Block::Pending);
        }
        let grid = self.grid.ok_or(Block::Grid)?;
        if self.now.saturating_sub(self.confirmed_at) > 5000 {
            return Err(Block::Stale);
        }
        if self.market.catching_up {
            return Err(Block::Updating);
        }
        if self.market.quote_error.is_some() {
            return Err(Block::Quote);
        }
        if matches!(
            self.market.depth_feed,
            DepthFeed::Resetting | DepthFeed::Interrupted
        ) {
            return Err(Block::Depth);
        }
        if self.market.depth_feed == DepthFeed::Level2 {
            if self
                .market
                .depth_at
                .is_none_or(|at| !Timed { value: (), at }.fresh(self.now))
            {
                return Err(Block::Depth);
            }
            let rows = |side| self.market.book.rows(side);
            let bids = rows(Side::Bid);
            let asks = rows(Side::Ask);
            if bids.iter().chain(asks).any(|l| l.at > self.now) {
                return Err(Block::Depth);
            }
            let b = bids.iter().map(|l| l.price).max();
            let a = asks.iter().map(|l| l.price).min();
            if b.zip(a).is_some_and(|(b, a)| b >= a) {
                return Err(Block::Crossed);
            }
        }
        let pair = seen.pair.ok_or(Block::Quote)?;
        if !grid.contains(pair.bid.value) || !grid.contains(pair.ask.value) {
            return Err(Block::Grid);
        }
        Ok(seen)
    }

    pub(super) fn intent(
        &self,
        side: Side,
        kind: OrderKind,
        price: Price,
        quantity: u32,
        instant: bool,
    ) -> Option<Intent> {
        let seen = self.entry().ok()?;
        if quantity == 0 || !self.grid?.contains(price) {
            return None;
        }
        if kind == OrderKind::Market {
            let pair = seen.pair?;
            if price
                != match side {
                    Side::Bid => pair.ask.value,
                    Side::Ask => pair.bid.value,
                }
            {
                return None;
            }
        }
        Some(Intent {
            seen,
            side,
            kind,
            price,
            quantity,
            instant,
            level: None,
        })
    }

    pub(super) fn owned(&self, o: &Working) -> bool {
        o.client == 4320
            && o.permanent_id > 0
            && o.confirmed
            && valid_price(o.price)
            && valid_size(o.remaining)
            && o.at > 0
            && o.at <= self.now
            && self
                .orders
                .iter()
                .filter(|other| other.permanent_id == o.permanent_id)
                .count()
                == 1
            && self.orders.contains(o)
    }

    pub(super) fn fill(&self, price: Price, at: i64) -> Option<Action> {
        (self.state == State::Ready
            && self.listing == Listing::Permitted
            && self.market.contract.valid()
            && valid_price(price)
            && at > 0
            && at <= self.now)
            .then(|| Action::FillTicket {
                contract: self.market.contract.clone(),
                price,
                at,
            })
    }
}
