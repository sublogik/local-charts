//! Values shared by the IBKR ticket, chart overlay and the reader. No clocks or I/O.
//! A request describes what the person saw. Only the trading port can make an order plan.

mod draft;
mod exits;
mod mapping;
mod numbers;
mod orders;
mod review;
mod rules;
pub use draft::*;
pub use exits::*;
pub use mapping::*;
pub use numbers::*;
pub use orders::*;
pub use review::*;
pub use rules::*;

use std::sync::Arc;

pub type Time = i64; // Unix milliseconds
pub type Text = Arc<str>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    Loading,
    Ready,
    Asleep,
    Lost(Text),
    ReadOnly(Text),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Environment {
    Live,
    Paper,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    pub code: Text,
    pub name: Text,
    pub currency: Text,
    pub environment: Option<Environment>,
    pub securities: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub account: Account,
    pub endpoint: Text,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Side {
    #[default]
    Buy,
    Sell,
}

impl Side {
    pub fn opposite(self) -> Self {
        match self {
            Self::Buy => Self::Sell,
            Self::Sell => Self::Buy,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Product {
    Stock,
    Future,
    Option,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listing {
    Unknown,
    Canadian,
    Us,
    OtherVerified([u8; 2]),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contract {
    pub conid: i32,
    pub symbol: Text,
    pub exchange: Text,
    pub listing: Listing,
    pub currency: Text,
    pub product: Product,
    pub expiry: Option<Text>,
    pub last_trade: Option<Time>,
    pub multiplier: Number,
    pub magnifier: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Session {
    #[default]
    Regular,
    Extended,
    EarlyAndDay,
    AllWeek,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tif {
    #[default]
    Day,
    Gtc,
    Gtd(Time),
    Ioc,
    Fok,
    Open,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Limit,
    Market,
    Stop,
    StopLimit,
    Trail,
    TrailLimit,
    MarketTouched,
    LimitTouched,
    MarketClose,
    LimitClose,
    MidPrice,
    Relative,
    Adaptive,
}

impl Kind {
    pub fn limit(self) -> bool {
        matches!(
            self,
            Self::Limit | Self::StopLimit | Self::LimitTouched | Self::LimitClose | Self::Adaptive
        )
    }

    pub fn trigger(self) -> bool {
        matches!(
            self,
            Self::Stop | Self::StopLimit | Self::MarketTouched | Self::LimitTouched
        ) || self.trailing()
    }

    pub fn trailing(self) -> bool {
        matches!(self, Self::Trail | Self::TrailLimit)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trigger {
    #[default]
    Default,
    Last,
    DoubleBidAsk,
    BidAsk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub start: Time,
    pub end: Time,
}

/// Allowed combinations from the contract, venue and IBKR's time-in-force matrix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub name: Text,
    pub bands: Arc<[Band]>,
    pub choices: Arc<[(Kind, Tif, Session)]>,
    pub triggers: Arc<[Trigger]>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Proof {
    pub live: bool,
    pub single_stop: bool,
    /// Includes OCA reduction, offline cancellation and late target (P3).
    pub pairs: bool,
    pub paired_trails: bool,
    pub weekend: bool,
    /// Includes server version 228 or newer and verified early hours.
    pub early: bool,
    pub staging: bool,
}

/// Immutable until the reader replaces the contract, a session, or a rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Market {
    pub contract: Contract,
    pub routes: Arc<[Route]>,
    pub hours: Arc<[(Session, Window)]>,
    pub proof: Proof,
    pub proven_bracket: Option<BracketProof>,
    pub as_of: Time,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timed<T> {
    pub value: T,
    pub at: Time,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    pub price: Number,
    pub size: Option<Number>,
    pub venue: Text,
    pub at: Time,
    pub received: Time,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quote {
    pub conid: i32,
    pub bid: Option<Level>,
    pub ask: Option<Level>,
    pub last: Option<Timed<Number>>,
    pub change_percent: Option<Timed<Number>>,
    pub shortable: Option<Timed<Number>>,
    pub fee_percent: Option<Timed<Number>>,
    pub delayed: bool,
    pub halted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub held: Number,
    pub average: Option<Number>,
    pub pnl: Option<Timed<Number>>,
    /// The keeper counts only actively protected units in this session.
    pub protected: Number,
    pub reserved: Number,
    pub at: Time,
}

impl Position {
    /// A stop IBKR says is active also consumes units. An incomplete
    /// reservation update cannot turn those units into a second exit.
    pub fn committed(&self) -> Number {
        self.reserved.max(self.protected)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Sale,
    Entry,
    Target(u8),
    Stop(u8),
    Master,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Working,
    Unconfirmed,
    PendingCancel,
    PendingChange,
    Held,
    Inactive,
    OutsideSession,
    TriggeredUnfilled,
    IgnoredHours,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Working {
    pub permanent_id: i64,
    /// The journal's plan, independent of the OCA pair. Absent for outside orders.
    pub plan: Option<u128>,
    pub owner: bool,
    pub role: Role,
    pub group: Option<Text>,
    pub side: Side,
    pub total: Number,
    pub filled: Number,
    pub terms: Terms,
    pub route: Text,
    pub session: Session,
    pub tif: Tif,
    pub status: Status,
    pub proposed: Option<Number>,
    pub at: Time,
}

/// The trading period the reader used for active protection. A session
/// change invalidates a review even with the same open orders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TradingPeriod {
    Regular,
    Extended,
    Early,
    Weekend,
    Closed,
}

/// One account and one real contract. The reader changes revision on any change
/// to positions, orders, reservations, exercise conflicts or the journal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Book {
    pub period: TradingPeriod,
    pub identity: Identity,
    pub conid: i32,
    pub revision: u64,
    pub position: Position,
    pub orders: Orders,
    pub complete_at: Time,
    pub unconfirmed: bool,
    pub exercise_conflict: bool,
    pub journal_ok: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trade {
    pub side: Side,
    pub price: Number,
    pub quantity: Number,
    pub commission: Option<Money>,
    pub realized: Option<Money>,
    pub at: Time,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Period {
    #[default]
    Today,
    Week,
    Month,
    Year,
    FiveYears,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History {
    pub conid: i32,
    pub period: Period,
    pub samples: Arc<[Timed<Number>]>,
}

/// The host publishes a coherent snapshot. All figures are timestamped at source.
/// The time zone is resolved outside drawing code, including when offline.
#[derive(Clone)]
pub struct Snapshot {
    pub state: State,
    pub now: Time,
    pub zone: jiff::tz::TimeZone,
    pub accounts: Arc<[Account]>,
    pub header_account: Option<Text>,
    /// The trading connection acknowledged arming for this exact session.
    /// Never derived from a saved setting, another account or the view itself.
    pub instant: Option<Identity>,
    pub market: Arc<Market>,
    pub presets: Arc<[Preset]>,
    pub us_listing: Option<Arc<Contract>>,
    pub book: Arc<Book>,
    pub quote: Arc<Quote>,
    pub trades: Arc<[Trade]>,
    pub history: Option<Arc<History>>,
    pub reply: Option<Arc<Preview>>,
    pub balances: Arc<Balances>,
    pub privacy: bool,
    pub replay: bool,
    pub synthetic: bool,
    pub gap_limit: GapLimit,
}

#[cfg(test)]
pub(crate) mod fixtures;
#[cfg(test)]
mod tests;

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("environment", &self.environment)
            .finish_non_exhaustive()
    }
}
